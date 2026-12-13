//! The device panel's page reads: the loopback panel pages and the operations transcript
//! (`/activity` and `/api/activity`), plus the journal/ops-frame seams (`/journal/read`,
//! `/ops/frame`, `/ops/frames`).
//!
//! Split from `http.rs`: these handlers share the panel gate (a loopback peer plus this
//! boot's panel token, or a verified principal) and the bounded audit/journal reads behind
//! them. They are `pub(super)` for the router assembly in the parent module. The shared
//! page-auth helpers (`page_api_binding`, `authorize_page_api`) and this boot's
//! `activity_facts` stay in the parent: every panel family binds its proof through them.
//! `device_console_page_enabled` also stays in the parent, where the router's `/console-app`
//! nest reads it.

use std::net::SocketAddr;

use axum::extract::ws::Message;
use axum::extract::{ConnectInfo, Query, State, WebSocketUpgrade};
use axum::http::{header, HeaderMap, Method, StatusCode, Uri};
use axum::response::{Html, IntoResponse, Response};
use axum::Json;
use serde::{Deserialize, Serialize};

use crate::activity;
use crate::browse::ops_frames;
use crate::panel;

use super::{
    activity_facts, authorize_page_api, error_response, now_ms, page_api_binding, panel_facts,
    AppState,
};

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
    after: Option<String>,
    /// The new-begin page size, clamped to `1..=200`. Late-end updates are outside it.
    limit: Option<u64>,
    /// The session the page is the document of. The selection rule accepts it only when
    /// the record knows it; an id the record does not know names nothing and is said as missing.
    session: Option<String>,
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
/// The device-side reading of `SUMMRISE_OPS_STREAM`. One parser drives both decisions so the
/// rollout classes cannot drift apart: `on` opens the additive wire keys and the frame plane;
/// `local` opens only the frame plane (mounting the web workspace is the console lane's choice);
/// `relay` keeps its legacy frame-plane behaviour but gets no new O1 behaviour; unset, empty,
/// `off`, `OFF`, `shadow` and any malformed value are off. Matching is literal — no trimming, no
/// case folding — so no off-path byte can change.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum OpsStreamMode {
    Off,
    Local,
    On,
    Relay,
}

impl OpsStreamMode {
    fn parse(value: Option<&str>) -> Self {
        match value {
            Some("on") => Self::On,
            Some("local") => Self::Local,
            Some("relay") => Self::Relay,
            _ => Self::Off,
        }
    }

    fn opens_wire_keys(self) -> bool {
        matches!(self, Self::On)
    }

    fn opens_frames(self) -> bool {
        matches!(self, Self::On | Self::Local | Self::Relay)
    }
}

/// The legacy wire shape opens only on the literal `on`; unset, empty, `off`, `OFF` and `shadow`
/// all keep the pre-M0 bytes.
fn ops_stream_from(value: Option<&str>) -> bool {
    OpsStreamMode::parse(value).opens_wire_keys()
}

fn ops_stream_enabled() -> bool {
    ops_stream_from(std::env::var("SUMMRISE_OPS_STREAM").ok().as_deref())
}

/// The frame plane opens on every enabled rollout stage (`local` is the stage that adds
/// `/ops/frames`; §10). The wire-shape gate above deliberately stays literal-`on` only, so this
/// separate decision never changes a pre-M0 byte on `/api/activity`.
fn ops_frames_enabled() -> bool {
    ops_frames_enabled_for(std::env::var("SUMMRISE_OPS_STREAM").ok().as_deref())
}

fn ops_frames_enabled_for(value: Option<&str>) -> bool {
    OpsStreamMode::parse(value).opens_frames()
}
/// The wire page mirrors `ActivityPage`'s declaration order exactly, so the `off` answer is the
/// same byte string the route produced before M0 — not merely the same JSON with sorted keys.
#[derive(Serialize)]
struct OpsWirePage<'a> {
    rows: Vec<OpsWireRow<'a>>,
    next: u64,
    more: bool,
    counts: &'a activity::GroupCounts,
}

/// The pre-M0 row, followed by T1's four optional keys. `off` supplies `None` for all four, so
/// `skip_serializing_if` removes them and the preceding 22 fields serialize in their old order.
#[derive(Serialize)]
struct OpsWireRow<'a> {
    id: u64,
    seq: u64,
    end_seq: Option<u64>,
    at_ms: u64,
    time: &'a str,
    started: &'a str,
    duration_ms: u64,
    running: bool,
    tool: &'a str,
    verb: &'a str,
    group: &'a str,
    decision: &'a str,
    status: &'a str,
    failed: bool,
    caller: &'a str,
    args: &'a str,
    outcome: &'a str,
    error: &'a str,
    run_id: &'a str,
    session: &'a str,
    turn: bool,
    turn_label: &'a str,
    #[serde(skip_serializing_if = "Option::is_none")]
    run: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    call: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    txn: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    actor: Option<&'a activity::ActivityRowActor>,
}

/// Project one bounded activity page onto the wire. Only the four optional keys differ between
/// the two stages; every other field keeps its name, order, and value.
fn ops_wire_json(page: &activity::ActivityPage, ops_stream: bool) -> String {
    let wire = OpsWirePage {
        rows: page
            .rows
            .iter()
            .map(|row| OpsWireRow {
                id: row.id,
                seq: row.seq,
                end_seq: row.end_seq,
                at_ms: row.at_ms,
                time: &row.time,
                started: &row.started,
                duration_ms: row.duration_ms,
                running: row.running,
                tool: &row.tool,
                verb: &row.verb,
                group: &row.group,
                decision: &row.decision,
                status: &row.status,
                failed: row.failed,
                caller: &row.caller,
                args: &row.args,
                outcome: &row.outcome,
                error: &row.error,
                run_id: &row.run_id,
                session: &row.session,
                turn: row.turn,
                turn_label: &row.turn_label,
                run: if ops_stream { row.run.as_deref() } else { None },
                call: if ops_stream {
                    row.call.as_deref()
                } else {
                    None
                },
                txn: if ops_stream { row.txn.as_deref() } else { None },
                actor: if ops_stream { row.actor.as_ref() } else { None },
            })
            .collect(),
        next: page.next,
        more: page.more,
        counts: &page.counts,
    };
    serde_json::to_string(&wire).expect("an activity page serializes")
}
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
/// relayed unchanged when the gate is off. With the gate on, the canonical `call` join key is
/// also emitted from the row's own `trace` — additive, never inferred from a payload value.
pub(super) async fn journal_read_api(
    State(app): State<AppState>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    method: Method,
    uri: Uri,
    Query(query): Query<JournalReadQuery>,
) -> Response {
    if !peer.ip().is_loopback() {
        return error_response(StatusCode::FORBIDDEN, "loopback_only", None);
    }
    let binding = page_api_binding(&method, &uri);
    if !app.panel_authorized_or_principal(&headers, &binding) {
        return error_response(StatusCode::FORBIDDEN, "unauthorized", None);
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
    let mut window: serde_json::Value = match serde_json::from_str(&text) {
        Ok(window) => window,
        Err(_) => return error_response(StatusCode::BAD_REQUEST, "journal_read_refused", None),
    };
    if ops_stream_enabled() {
        if let Some(rows) = window
            .get_mut("rows")
            .and_then(serde_json::Value::as_array_mut)
        {
            for row in rows.iter_mut() {
                if row.get("call").is_none() {
                    if let Some(call) = row.get("trace").and_then(serde_json::Value::as_str) {
                        row["call"] = serde_json::json!(call);
                    }
                }
            }
        }
    }
    Json(window).into_response()
}

/// `GET /ops/frame`: the frame seam M1 will delegate to. In M0 there is no managed Chrome and no
/// frame transport, so the route exists and dispatches to the closed E6 empty state only. It never
/// touches a legacy route's answer, and it is gated exactly like the other device-local reads.
pub(super) async fn ops_frame(
    State(app): State<AppState>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    method: Method,
    uri: Uri,
) -> Response {
    if !peer.ip().is_loopback() {
        return error_response(StatusCode::FORBIDDEN, "loopback_only", None);
    }
    let binding = page_api_binding(&method, &uri);
    if !app.panel_authorized_or_principal(&headers, &binding) {
        return error_response(StatusCode::FORBIDDEN, "unauthorized", None);
    }
    let (code, label) = activity::EMPTY_STATE_KEYS[5];
    error_response(
        StatusCode::SERVICE_UNAVAILABLE,
        "E6-no-managed-chrome",
        Some(format!(
            "{code} {label}: the ops frame channel opens in M1, not in M0"
        )),
    )
}

#[derive(Debug, Deserialize)]
pub(super) struct OpsFramesParams {
    target: Option<String>,
    mode: Option<String>,
}

/// `GET /ops/frames` — the device half of the M1-T4 publisher chain. Loopback + this boot's panel
/// token, like every other device-local read; a viewer without either is refused before the flag is
/// even consulted. When the flag is off the route keeps the exact 503/`ops_disabled` semantics the
/// console gate uses, so flipping it on is the only way any frame leaves the device.
pub(super) async fn ops_frames_ws(
    State(app): State<AppState>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    _method: Method,
    uri: Uri,
    Query(params): Query<OpsFramesParams>,
    upgrade: Option<WebSocketUpgrade>,
) -> Response {
    if !peer.ip().is_loopback() {
        return error_response(StatusCode::FORBIDDEN, "loopback_only", None);
    }
    let binding = crate::principal::RequestBinding::WsOpen(uri.path());
    if !app.panel_authorized_or_principal(&headers, &binding) {
        return error_response(StatusCode::FORBIDDEN, "unauthorized", None);
    }
    if !ops_frames_enabled() {
        return error_response(
            StatusCode::SERVICE_UNAVAILABLE,
            "ops_disabled",
            Some("the ops frame channel is off".to_owned()),
        );
    }
    let Some(target) = params.target.as_deref().filter(|target| !target.is_empty()) else {
        return error_response(StatusCode::BAD_REQUEST, "target_required", None);
    };
    if params.mode.as_deref().is_some_and(|mode| mode != "live") {
        return error_response(StatusCode::BAD_REQUEST, "unsupported_mode", None);
    }
    let Some(upgrade) = upgrade else {
        return error_response(
            StatusCode::NOT_IMPLEMENTED,
            "upgrade_required",
            Some("the frame channel is WebSocket-only".to_owned()),
        );
    };
    let target = target.to_owned();
    upgrade
        .protocols(["ops.frames.v1"])
        .on_upgrade(move |mut socket| async move {
            // `browser.cast` owns the one CDP `Page.startScreencast` per target and returns its
            // *cached newest frame immediately*. Calling it from this select loop would therefore
            // never park and would peg a tokio worker per viewer. A parked pump reads that cache at
            // a bounded cadence and sends only changed frames; the viewer awaits a real channel
            // event, and `send().await` gives backpressure when a viewer is slow.
            let mut publisher = ops_frames::FramePublisher::new(1);
            let (mut pump, mut arrivals) = ops_frames::FrameArrivals::channel(16);
            let browser = app.browser.clone();
            let pump_target = target.clone();
            let producer = tokio::spawn(async move {
                pump.run(|| {
                    let browser = browser.clone();
                    let target = pump_target.clone();
                    async move {
                        browser.cast(&target).await.map(|cast| {
                            ops_frames::DeviceFrame::from_cast(&cast)
                        }).map_err(|_| ())
                    }
                })
                .await;
            });
            loop {
                tokio::select! {
                    incoming = socket.recv() => match incoming {
                        Some(Ok(Message::Text(text))) => {
                            let value = serde_json::from_str::<serde_json::Value>(text.as_str())
                                .unwrap_or(serde_json::Value::Null);
                            let control = if value.get("keyframe") == Some(&serde_json::json!(true)) {
                                Some("keyframe")
                            } else if value.get("pause").is_some() {
                                Some("pause")
                            } else {
                                value.get("target").and_then(serde_json::Value::as_str).map(|_| "target")
                            };
                            if let Some(control) = control {
                                // A keyframe request is acknowledged; CDP's next emitted JPEG is an
                                // I-frame. No control echo is published into the frame stream: that
                                // echo was the observed `relay_rejected/frame_malformed`.
                                let ack = serde_json::json!({ "control": control, "applied": true });
                                if socket.send(Message::Text(ack.to_string())).await.is_err() {
                                    break;
                                }
                            }
                        }
                        Some(Ok(Message::Close(_))) | None => break,
                        _ => {}
                    },
                    arrival = arrivals.recv() => match arrival {
                        Some(ops_frames::FrameArrival::Frame(frame)) => {
                            if let Some(value) = publisher.push(&frame) {
                                if socket.send(Message::Text(value.to_string())).await.is_err() {
                                    break;
                                }
                            }
                        }
                        Some(ops_frames::FrameArrival::E6) => {
                            // A missing pack or a dead browser is an E6 empty state, not silence.
                            let e6 = ops_frames::FrameEnvelope::e6().into_value();
                            let _ = socket.send(Message::Text(e6.to_string())).await;
                            break;
                        }
                        None => break, // the producer ended without a labelled frame
                    },
                }
            }
            producer.abort();
        })
        .into_response()
}

#[cfg(test)]
mod tests {
    use super::super::*;
    use super::*;

    use std::fs;

    use axum::body::Body;
    use axum::http::Request;
    use serde_json::{json, Value};
    use tower::ServiceExt;

    use crate::http::tests::{
        call_begin, call_end, client, client_session_call, fixture, get, get_text, orphan_audit,
        panel_meta, principal_panel_app, principal_panel_credential, principal_panel_device,
        principal_panel_request, send, send_raw, served_token, token_hex, write_audit, Fixture,
        McpClient, OpsEnvGuard, PanelServer, OPS_ENV_LOCK, OPS_ROW_KEYS,
    };

    /// The ledger is built from the same facts: an orphan keeps the claim its `txn.begin` row
    /// carries in this tail, while its receipt (counts and declared ending) is not retained.
    #[tokio::test]
    async fn the_activity_ledger_shows_an_orphans_claim_but_not_its_receipt() {
        let fixture = fixture("activity-orphan-purpose", None);
        write_audit(&fixture, &orphan_audit());
        let client = client();
        let server = PanelServer::start(fixture.app()).await;

        let (status, html) = get_text(&client, &format!("{}/activity", server.base_url)).await;
        assert_eq!(status, StatusCode::OK);
        // The Overview IA paints one workspace event list: an orphan keeps the transaction id the
        // audit carried, its claim is the begin row's own argument, and no receipt ending is invented.
        let start = html
            .find(r#"<ol class="workspace-event-list""#)
            .expect("the workspace event list is drawn");
        let end = html[start..].find("</ol>").expect("the event list closes");
        let events = &html[start..start + end];

        assert!(
            events.contains(r#"data-txn="txn-gone""#),
            "the orphan's transaction id survives as evidence: {events}"
        );
        assert!(
            events.contains("purpose=fix the parser"),
            "the claim comes from the audit's own begin row: {events}"
        );
        assert!(
            !events.contains("Committed.") && !events.contains("Aborted."),
            "a missing receipt declares no ending: {events}"
        );
        assert!(
            events.contains(r#"data-group="other""#) && !events.contains(r#"data-group="machine""#),
            "an orphan's scope is unknown, so no machine group is guessed: {events}"
        );
    }
    /// `/api/activity` follows the panel's dual-read: this boot's token first (short-circuit),
    /// then only a verified C1 principal - never the legacy frames-only console grant.
    #[allow(clippy::await_holding_lock)]
    #[tokio::test]
    async fn the_activity_route_prefers_the_panel_token_and_admits_only_a_principal() {
        use crate::principal::RequestBinding;
        use ed25519_dalek::Signer;
        use summrise_protocol::Role;

        let _guard = crate::node::EPOCH_TEST_LOCK
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        crate::node::seed_pin(crate::node::WorkspacePin::from_credential(
            &"07".repeat(16),
            1,
        ));
        let fixture = fixture("activity-principal", None);
        fixture.store.save(&fixture.store.initial()).expect("state");
        let app = principal_panel_app(&fixture);

        let (status, html) = send_raw(
            app.clone(),
            principal_panel_request("GET", "/activity", None, None, None),
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        let panel_token = panel_meta(&html).expect("the activity page carries the panel token");

        let binding = RequestBinding::PageApi {
            method: "GET",
            path: "/api/activity",
            body: None,
        };
        let credential = principal_panel_credential(Role::Admin, &binding);

        // Both credentials: the token answers, and the proof is left unconsumed.
        let (status, _) = send(
            app.clone(),
            principal_panel_request(
                "GET",
                "/api/activity",
                Some(&credential),
                Some(&panel_token),
                None,
            ),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "the token admits the call");

        // The same proof, now alone, still verifies: the token short-circuit spent no nonce.
        let (status, value) = send(
            app.clone(),
            principal_panel_request("GET", "/api/activity", Some(&credential), None, None),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "the proof was not burned: {value}");

        // And now it is spent.
        let (status, _) = send(
            app.clone(),
            principal_panel_request("GET", "/api/activity", Some(&credential), None, None),
        )
        .await;
        assert_eq!(status, StatusCode::FORBIDDEN, "a replayed proof is refused");

        // A grant the door itself admits as a legacy frames-only credential is still not a
        // panel credential: the route refuses it.
        let console_key = ed25519_dalek::SigningKey::from_bytes(&[0x44; 32]);
        let grant = summrise_core::grant::Grant {
            device_id: principal_panel_device(),
            tools: vec![crate::ops_console::OPS_FRAMES_TOOL.to_owned()],
            expires_at_ms: now_ms().max(0) as u64 + 60_000,
            allow_destructive: false,
            nonce: "22".repeat(16),
            grant_epoch: 0,
        };
        let signature =
            console_key.sign(summrise_core::grant::canonical_message(&grant).as_bytes());
        let grant_text = serde_json::to_string(&summrise_core::grant::GrantEnvelope {
            grant,
            signature: signature
                .to_bytes()
                .iter()
                .map(|byte| format!("{byte:02x}"))
                .collect(),
        })
        .expect("a grant envelope");
        let auth = crate::ops_console::ConsoleAuth {
            device_id: Some(principal_panel_device()),
            key: Some(console_key.verifying_key()),
            c1_verify: true,
            ..crate::ops_console::ConsoleAuth::default()
        };
        let target = format!("panel:{}", principal_panel_device());
        let door = crate::remote::PrincipalDoor::new(&target, &auth.principal_replay, auth.key);
        let mut grant_headers = HeaderMap::new();
        grant_headers.insert(
            crate::ops_console::CONSOLE_GRANT_HEADER,
            grant_text.parse().expect("a header value"),
        );
        let admitted = authorize_page_api(
            Some(&door),
            &auth,
            &grant_headers,
            &binding,
            now_ms().max(0) as u64,
        );
        assert!(
            matches!(admitted, Ok(crate::ops_console::Admission::Legacy)),
            "the grant is a valid legacy admission: {admitted:?}"
        );
        let mut request = Request::builder()
            .method("GET")
            .uri("/api/activity")
            .header(crate::ops_console::CONSOLE_GRANT_HEADER, &grant_text)
            .body(Body::empty())
            .expect("the request builds");
        request
            .extensions_mut()
            .insert(ConnectInfo(SocketAddr::from(([127, 0, 0, 1], 23_456))));
        let (status, value) = send(app, request).await;
        assert_eq!(status, StatusCode::FORBIDDEN);
        assert_eq!(value["error"], "unauthorized");
    }
    async fn activity_query(
        client: &reqwest::Client,
        base_url: &str,
        token: &str,
        query: &str,
    ) -> (StatusCode, Value) {
        let response = client
            .get(format!("{base_url}/api/activity{query}"))
            .header("x-summrise-panel", token)
            .send()
            .await
            .expect("the activity route answers");
        let status = response.status();
        let text = response.text().await.expect("the answer is text");

        (
            status,
            serde_json::from_str(&text).expect("the answer is JSON"),
        )
    }
    async fn activity_answer(
        client: &reqwest::Client,
        base_url: &str,
        token: &str,
        after: &str,
        limit: u64,
    ) -> (StatusCode, Value) {
        activity_query(
            client,
            base_url,
            token,
            &format!("?after={after}&limit={limit}"),
        )
        .await
    }
    #[tokio::test]
    async fn the_transcript_page_is_loopback_only_and_needs_the_panel_token() {
        let fixture = fixture("activity-loopback", None);
        write_audit(
            &fixture,
            &[
                call_begin(1, 1_761_566_401_000, "files.list", None),
                call_end(1, 1_761_566_401_100, true, None),
            ],
        );
        let app = fixture.app();
        let remote = SocketAddr::from(([203, 0, 113, 10], 40_123));

        // The page carries this boot's token, so a request that reached the listener through
        // something else gets no page.
        let mut request = get("/activity", None);
        request.extensions_mut().insert(ConnectInfo(remote));
        let response = app
            .clone()
            .oneshot(request)
            .await
            .expect("the router answers");
        assert_eq!(response.status(), StatusCode::FORBIDDEN);
        let bytes = axum::body::to_bytes(response.into_body(), 1 << 20)
            .await
            .expect("the refusal is readable");
        let refusal: Value = serde_json::from_slice(&bytes).expect("the refusal is JSON");
        assert_eq!(refusal, json!({ "error": "loopback_only" }));

        let mut request = get("/activity", None);
        request
            .extensions_mut()
            .insert(ConnectInfo(loopback_addr(0)));
        let response = app
            .clone()
            .oneshot(request)
            .await
            .expect("the router answers");
        assert_eq!(response.status(), StatusCode::OK);
        let bytes = axum::body::to_bytes(response.into_body(), 1 << 20)
            .await
            .expect("the page is readable");
        let html = String::from_utf8_lossy(&bytes).into_owned();
        let token = panel_meta(&html).expect("the transcript carries this boot's token");
        assert_eq!(token.len(), 64, "the token is 32 bytes as hex: {token}");
        assert!(
            token
                .bytes()
                .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte)),
            "the token is lowercase hex: {token}"
        );
        assert_eq!(
            html.matches(&token).count(),
            3,
            "the token appears in the meta tag and the two panel forms, nowhere else"
        );
        assert_eq!(
            html.matches(&format!(r#"name="panel_token" value="{token}""#))
                .count(),
            2,
            "both native POST forms carry this boot's token"
        );

        // The streaming route is the other half of the same page: without the panel token it is
        // refused even on loopback.
        let mut request = get("/api/activity", None);
        request
            .extensions_mut()
            .insert(ConnectInfo(loopback_addr(0)));
        let (status, answer) = send(app.clone(), request).await;
        assert_eq!(status, StatusCode::FORBIDDEN);
        assert_eq!(answer, json!({ "error": "unauthorized" }));

        // The right token on the wrong peer is still refused: the token exists only on this machine.
        let mut request = Request::builder()
            .method("GET")
            .uri("/api/activity")
            .header("x-summrise-panel", &token)
            .body(Body::empty())
            .expect("the request builds");
        request.extensions_mut().insert(ConnectInfo(remote));
        let (status, answer) = send(app, request).await;
        assert_eq!(status, StatusCode::FORBIDDEN);
        assert_eq!(answer, json!({ "error": "loopback_only" }));
    }
    #[tokio::test]
    async fn the_transcript_run_detail_names_the_session_and_the_command() {
        let fixture = fixture("activity-run-detail", None);
        write_audit(
            &fixture,
            &[
                call_begin(
                    1,
                    1_761_566_401_000,
                    "terminal.write",
                    Some("session=session-1"),
                ),
                call_end(1, 1_761_566_401_100, true, None),
                call_begin(2, 1_761_566_402_000, "runs.exec", Some("echo srm_deadbeef")),
                call_end(2, 1_761_566_402_040, true, Some("run-1")),
            ],
        );
        let record = serde_json::json!({
            "id": "run-1",
            "command": "cmd /c echo srm_deadbeef0123456789",
            "args": [],
            "cwd": "C:\\ProgramData\\Summrise\\workspace",
            "exit_code": 0,
            "timed_out": false,
            "duration_ms": 42,
            "started_at_ms": 1_761_566_402_000u64,
            "stdout_bytes": 26,
            "stderr_bytes": 0
        });
        std::fs::write(
            fixture.config.data.join("runs.jsonl"),
            format!("{record}\n"),
        )
        .expect("the run history is written");

        let client = client();
        let server = PanelServer::start(fixture.app()).await;
        let (status, html) = get_text(&client, &format!("{}/activity", server.base_url)).await;
        assert_eq!(status, StatusCode::OK);
        let token = panel_meta(&html).expect("the page carries the panel token");

        // The Overview IA attributes the terminal call on its event row; a run is shown by its own
        // tool evidence, while its id and command stay on the run-detail route below.
        let events_at = html
            .find(r#"<ol class="workspace-event-list""#)
            .expect("the workspace event list is drawn");
        let events_end = html[events_at..].find("</ol>").expect("the list closes");
        let events = &html[events_at..events_at + events_end];
        // The Overview IA shows only recorded sessions the registry knows; the audit row is the
        // authority for this call's explicit session argument.
        let audit = fs::read_to_string(fixture.config.data.join("events.jsonl"))
            .expect("the audit is written");
        assert!(
            audit.lines().any(|line| {
                let row: Value = serde_json::from_str(line).expect("an audit line is JSON");
                row["tool"] == json!("terminal.write") && row["args"] == json!("session=session-1")
            }),
            "the terminal call names its session: {audit}"
        );
        assert!(
            events.contains(r#"data-evidence="tool">runs.exec<"#)
                && events.contains("echo srm_deadbeef"),
            "the run call carries its own command as evidence: {events}"
        );

        let answer = client
            .get(format!("{}/api/runs/run-1", server.base_url))
            .header("x-summrise-panel", &token)
            .send()
            .await
            .expect("the run detail route answers");
        assert_eq!(answer.status(), StatusCode::OK);
        let body: Value = serde_json::from_str(&answer.text().await.expect("the answer is text"))
            .expect("the answer is JSON");
        assert_eq!(
            body["run"]["command"], "cmd /c echo srm_deadbeef0123456789",
            "the expand reads the command the audit deliberately does not carry: {body}"
        );
        assert_eq!(
            body["run"]["id"],
            json!("run-1"),
            "the run the page's event named is the one the detail route resolves: {body}"
        );
    }
    #[tokio::test]
    async fn the_activity_route_streams_rows_after_a_cursor_and_reports_more() {
        let fixture = fixture("activity-cursor", None);
        let at = 1_761_566_401_000;
        write_audit(
            &fixture,
            &[
                call_begin(1, at, "runs.exec", Some("echo one")),
                call_end(1, at + 100, true, Some("run-1")),
                call_begin(2, at + 1_000, "files.read", Some("notes.txt")),
                call_end(2, at + 1_100, true, None),
                call_begin(3, at + 2_000, "terminal.write", Some("session=session-1")),
                call_end(3, at + 2_100, true, None),
            ],
        );
        let client = client();
        let server = PanelServer::start(fixture.app()).await;
        let (status, html) = get_text(&client, &format!("{}/activity", server.base_url)).await;
        assert_eq!(status, StatusCode::OK);
        let token = panel_meta(&html).expect("the page carries the panel token");
        // The Overview IA dropped the page's `data-boot`; the router's own boot is the cursor id.
        let boot = test_boot().to_string();

        let (status, first) =
            activity_answer(&client, &server.base_url, &token, &format!("{boot}.0"), 2).await;
        assert_eq!(status, StatusCode::OK);
        let rows = first["rows"].as_array().expect("the page carries rows");
        assert_eq!(rows.len(), 2, "the limit is the page size: {first}");
        assert_eq!(rows[0]["tool"], "runs.exec", "oldest first: {first}");
        assert_eq!(rows[1]["tool"], "files.read", "oldest first: {first}");
        assert_eq!(first["more"], true, "a third row is not in this page");

        let next = first["next"].as_u64().expect("the page carries its cursor");
        let (status, second) = activity_answer(
            &client,
            &server.base_url,
            &token,
            &format!("{boot}.{next}"),
            2,
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        let rows = second["rows"].as_array().expect("the page carries rows");
        assert_eq!(
            rows.last().map(|row| row["tool"].clone()),
            Some(json!("terminal.write")),
            "the rest of the record ends with the third call: {second}"
        );
        assert!(
            rows.iter().any(|row| row["id"] == json!(3)),
            "the third call is not skipped: {second}"
        );
        assert_eq!(second["more"], false, "nothing follows the last row");

        // A cursor from another boot is not this boot's numbering: the route answers the newest
        // window rather than nothing for a page whose cursor is stale.
        let stale = boot
            .parse::<u64>()
            .expect("the boot id is decimal")
            .saturating_add(1);
        let (status, restarted) =
            activity_answer(&client, &server.base_url, &token, &format!("{stale}.0"), 2).await;
        assert_eq!(status, StatusCode::OK);
        assert!(
            !restarted["rows"]
                .as_array()
                .expect("the page carries rows")
                .is_empty(),
            "a stale cursor still answers rows: {restarted}"
        );
    }
    #[tokio::test]
    async fn the_activity_route_needs_the_panel_token() {
        let fixture = fixture("activity-token", None);
        write_audit(
            &fixture,
            &[
                call_begin(1, 1_761_566_401_000, "files.list", None),
                call_end(1, 1_761_566_401_100, true, None),
                call_begin(2, 1_761_566_402_000, "runs.exec", Some("false")),
                call_end(2, 1_761_566_402_100, false, None),
                call_begin(3, 1_761_566_403_000, "terminal.write", None),
            ],
        );
        let client = client();
        let server = PanelServer::start(fixture.app()).await;
        let (status, html) = get_text(&client, &format!("{}/activity", server.base_url)).await;
        assert_eq!(status, StatusCode::OK);
        let token = panel_meta(&html).expect("the page carries the panel token");

        let anonymous = client
            .get(format!("{}/api/activity", server.base_url))
            .send()
            .await
            .expect("the anonymous request runs");
        assert_eq!(anonymous.status(), StatusCode::FORBIDDEN);

        let wrong = format!(
            "{}{}",
            if token.starts_with('0') { '1' } else { '0' },
            &token[1..]
        );
        let refused = client
            .get(format!("{}/api/activity", server.base_url))
            .header("x-summrise-panel", &wrong)
            .send()
            .await
            .expect("the refused request runs");
        assert_eq!(refused.status(), StatusCode::FORBIDDEN);

        let answer = client
            .get(format!("{}/api/activity", server.base_url))
            .header("x-summrise-panel", &token)
            .send()
            .await
            .expect("the authorized request runs");
        assert_eq!(answer.status(), StatusCode::OK);
        let text = answer.text().await.expect("the answer is text");
        let body: Value = serde_json::from_str(&text).expect("the answer is JSON");
        let object = body.as_object().expect("the answer is an object");
        assert_eq!(
            object.len(),
            4,
            "the answer is exactly rows, next, more and counts: {text}"
        );
        for key in ["rows", "next", "more", "counts"] {
            assert!(object.contains_key(key), "the answer carries {key}: {text}");
        }
        assert_eq!(body["counts"]["total"], 3, "{text}");
        assert_eq!(body["counts"]["failed"], 1, "{text}");
        assert_eq!(body["counts"]["groups"]["files"], 1, "{text}");
        assert_eq!(body["counts"]["groups"]["runs"], 1, "{text}");
        assert_eq!(body["counts"]["groups"]["terminal"], 1, "{text}");
        assert_eq!(body["counts"]["groups"]["other"], 0, "{text}");
        let rows = body["rows"].as_array().expect("the answer carries rows");
        assert_eq!(rows.len(), 3, "{text}");
        assert!(
            rows[0]["end_seq"].is_u64(),
            "a completed row carries its end sequence: {text}"
        );
        assert!(
            rows[1]["end_seq"].is_u64(),
            "a completed row carries its end sequence: {text}"
        );
        assert_eq!(
            rows[2]["end_seq"],
            Value::Null,
            "a running row's end sequence is null: {text}"
        );
        assert!(
            !text.contains(&token),
            "the page token never travels in the body: {text}"
        );
    }
    /// `?txn=<id>` names the expanded entry; without it, the newest entry is the default (no
    /// working record exists on this fixture).
    #[tokio::test]
    async fn the_activity_page_expands_the_transaction_the_query_names() {
        let fixture = fixture("activity-txn", None);
        let at = 1_761_566_400_000u64;
        let lines = vec![
            json!({
                "id": 1, "ts_ms": at, "event": "begin", "tool": "txn.begin",
                "decision": "allow", "transport": "loopback", "args": "purpose=fix the parser"
            }),
            json!({
                "id": 1, "ts_ms": at + 5, "event": "end", "ok": true,
                "outcome": "started", "transport": "loopback", "txn": "txn-1"
            }),
            json!({
                "id": 2, "ts_ms": at + 1_000, "event": "begin", "tool": "files.read",
                "decision": "allow", "transport": "loopback", "txn": "txn-1"
            }),
            json!({
                "id": 2, "ts_ms": at + 1_100, "event": "end", "ok": true,
                "transport": "loopback", "txn": "txn-1"
            }),
            json!({
                "id": 3, "ts_ms": at + 30_000, "event": "begin", "tool": "txn.begin",
                "decision": "allow", "transport": "loopback", "args": "purpose=verify the suite"
            }),
            json!({
                "id": 3, "ts_ms": at + 30_005, "event": "end", "ok": true,
                "outcome": "started", "transport": "loopback", "txn": "txn-2"
            }),
            json!({
                "id": 4, "ts_ms": at + 31_000, "event": "begin", "tool": "files.list",
                "decision": "allow", "transport": "loopback", "txn": "txn-2"
            }),
            json!({
                "id": 4, "ts_ms": at + 31_100, "event": "end", "ok": true,
                "transport": "loopback", "txn": "txn-2"
            }),
        ];
        write_audit(&fixture, &lines);
        let client = client();
        let server = PanelServer::start(fixture.app()).await;

        let (status, default) = get_text(&client, &format!("{}/activity", server.base_url)).await;
        assert_eq!(status, StatusCode::OK);
        // The single Overview IA has one flat event list: both retained transactions appear as
        // evidence, and `?txn=` is a legacy hint that cannot hide or invent a second expansion.
        assert!(
            default.contains(r#"data-evidence="transaction">txn-1<"#)
                && default.contains(r#"data-evidence="transaction">txn-2<"#)
                && default.contains("purpose=fix the parser")
                && default.contains("purpose=verify the suite"),
            "both transactions keep their own claim in the newest window: {default}"
        );

        let (status, selected) =
            get_text(&client, &format!("{}/activity?txn=txn-1", server.base_url)).await;
        assert_eq!(status, StatusCode::OK);
        assert!(
            selected.contains(r#"data-evidence="transaction">txn-1<"#)
                && selected.contains(r#"data-evidence="transaction">txn-2<"#),
            "the named transaction is present and the other is not substituted: {selected}"
        );
        assert!(
            !selected.contains(r#"data-txn="txn-1" data-expanded="#),
            "the Overview IA has no second expanded ledger: {selected}"
        );
    }
    /// The document is the session the query names: its goal is the title, and a session the record
    /// does not know is named as missing rather than silently replaced by another.
    #[tokio::test]
    async fn the_activity_page_is_the_document_of_the_session_the_query_names() {
        let fixture = fixture("activity-session-query", Some(&token_hex()));
        let client = client();
        let server = PanelServer::start(fixture.app()).await;
        let mut mcp = McpClient::start(&server.base_url, &token_hex()).await;
        let first = mcp
            .call(
                "terminal.create",
                json!({ "kind": "pty", "goal": "read the installer's config" }),
            )
            .await;
        let first = first["id"].as_str().expect("a session id").to_owned();
        let second = mcp
            .call(
                "terminal.create",
                json!({ "kind": "pty", "goal": "ship the spine this week" }),
            )
            .await;
        let second = second["id"].as_str().expect("a session id").to_owned();
        assert_ne!(first, second, "two sessions were opened");

        let (status, html) = get_text(
            &client,
            &format!("{}/activity?session={second}", server.base_url),
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        // The Overview IA selects one workspace session: its link is marked active and its own
        // goal is the summary, with no second session's claim mixed in.
        assert!(
            html.contains(&format!(
                r#"data-session="{second}" data-active-session="true""#
            )),
            "the query selects its session: {html}"
        );
        let summary_at = html
            .find(r#"<div class="workspace-session-summary""#)
            .expect("the selected session's summary is drawn");
        let summary_end = html[summary_at..]
            .find("</div>")
            .expect("the session summary closes");
        let summary = &html[summary_at..summary_at + summary_end];
        assert!(
            summary.contains(&format!("<h3>{second}</h3>")),
            "the selected session owns the summary: {summary}"
        );
        assert!(
            summary.contains("ship the spine this week"),
            "the selected session's goal is shown: {summary}"
        );
        assert!(
            !summary.contains("read the installer's config"),
            "another session's goal is never shown: {summary}"
        );

        let (status, html) = get_text(
            &client,
            &format!("{}/activity?session=nope", server.base_url),
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        assert!(
            html.contains(
                "Session nope is not in this workspace window. No other Session was substituted."
            ),
            "the page names the session the query asked for: {html}"
        );
        assert!(
            html.contains(r#"role="alert""#),
            "the unknown session is announced: {html}"
        );
        assert!(
            !html.contains(r#"<div class="workspace-session-summary""#),
            "a session the record does not know substitutes no other session: {html}"
        );
    }
    fn activity_app(fixture: &Fixture, device: &crate::mcp::DeviceServer) -> Router {
        let state = AppState {
            token: None,
            store: fixture.store.clone(),
            release: fixture.config.release(),
            helper: None,
            data: fixture.config.data.clone(),
            files_root: fixture.config.files_root.clone(),
            port: 0,
            panel_token: "test-panel-token".to_owned(),
            boot: 1,
            audit: Arc::new(crate::mcp::Audit::new(&fixture.config.data)),
            supervised: false,
            restart: restart::none(),
            terminal: device.terminal_registry(),
            browser: Arc::new(browser::BrowserRegistry::new(
                &fixture.config.data,
                &fixture.config.install,
            )),
            txns: Arc::clone(device.txns()),
            baselines: Arc::new(Baselines::new()),
            bus: None,
            console_auth: crate::ops_console::ConsoleAuth::default(),
        };
        Router::new()
            .route("/activity", axum::routing::get(activity_page))
            .with_state(state)
    }
    /// Run the real dispatcher and serve its retained audit through the normal activity route.
    /// This keeps client policy, child outcomes, receipts and the page's facts on the same registries.
    #[tokio::test]
    async fn activity_process_effects_follow_real_execution_and_policy() {
        let fixture = fixture("activity-real-processes", None);
        let device = crate::mcp::DeviceServer::new(&fixture.config, terminal::Limits::default());
        let scopes = vec!["*".to_owned()];
        let caller = crate::mcp::Caller::Console {
            token_id: "process-client",
            scopes: &scopes,
            allow_destructive: true,
            arrival: crate::mcp::Arrival::Console,
            trace: None,
        };
        let create = device
            .handle(
                &json!({
                    "jsonrpc": "2.0", "id": 1, "method": "tools/call",
                    "params": { "name": "terminal.create", "arguments": { "kind": "pty" } }
                }),
                caller,
            )
            .await;
        let created: Value =
            serde_json::from_str(create["result"]["content"][0]["text"].as_str().unwrap()).unwrap();
        let session = created["id"]
            .as_str()
            .expect("client creates a real session");
        let server = PanelServer::start(activity_app(&fixture, &device)).await;
        let http = client();
        let timeout_command = if cfg!(windows) {
            "ping -n 5 127.0.0.1 >NUL"
        } else {
            "sleep 5"
        };
        let denied_scopes = vec!["files.*".to_owned()];
        let cases = [
            (
                "nonzero",
                json!({"command": "exit 7", "shell": true}),
                true,
                true,
                1,
                1,
                0,
            ),
            (
                "timeout",
                json!({"command": timeout_command, "shell": true, "timeout_ms": 50}),
                true,
                true,
                1,
                1,
                0,
            ),
            (
                "missing-program",
                json!({"command": "summrise-no-such-process-round27"}),
                true,
                true,
                0,
                1,
                0,
            ),
            (
                "invalid-cwd",
                json!({"command": "unused", "cwd": "../"}),
                true,
                true,
                0,
                1,
                0,
            ),
            ("arguments", json!({"command": 7}), true, true, 0, 1, 0),
            (
                "approval",
                json!({"command": "exit 0", "shell": true}),
                true,
                false,
                0,
                0,
                1,
            ),
            (
                "denied",
                json!({"command": "exit 0", "shell": true}),
                false,
                true,
                0,
                0,
                1,
            ),
        ];
        for (label, mut arguments, covered, consent, _processes, calls, refusals) in cases {
            let begun = device.handle(&json!({
                "jsonrpc": "2.0", "id": 2, "method": "tools/call",
                "params": { "name": "txn.begin", "arguments": { "session": session, "purpose": label } }
            }), caller).await;
            let begun: Value =
                serde_json::from_str(begun["result"]["content"][0]["text"].as_str().unwrap())
                    .unwrap();
            let txn = begun["txn"].as_str().unwrap();
            arguments["txn"] = json!(txn);
            let reply = device
                .handle(
                    &json!({
                        "jsonrpc": "2.0", "id": 3, "method": "tools/call",
                        "params": { "name": "runs.exec", "arguments": arguments }
                    }),
                    crate::mcp::Caller::Console {
                        token_id: "process-client",
                        scopes: if covered { &scopes } else { &denied_scopes },
                        allow_destructive: consent,
                        arrival: crate::mcp::Arrival::Console,
                        trace: None,
                    },
                )
                .await;
            if label == "arguments" {
                assert_eq!(reply["error"]["code"], -32602, "{label}: {reply}");
            } else if refusals == 0 {
                assert_eq!(reply["result"]["isError"], true, "{label}: {reply}");
            } else {
                assert!(reply["error"].is_object(), "{label}: {reply}");
            }
            let committed = device
                .handle(
                    &json!({
                        "jsonrpc": "2.0", "id": 4, "method": "tools/call",
                        "params": { "name": "txn.commit", "arguments": { "txn": txn } }
                    }),
                    caller,
                )
                .await;
            let receipt: Value =
                serde_json::from_str(committed["result"]["content"][0]["text"].as_str().unwrap())
                    .unwrap();
            assert_eq!(receipt["observed"]["calls"], calls, "{label}: {receipt}");
            assert_eq!(
                receipt["observed"]["failures"],
                if refusals == 0 { 1 } else { 0 },
                "{label}: {receipt}"
            );
            assert_eq!(
                receipt["observed"]["refusals"], refusals,
                "{label}: {receipt}"
            );
            let (status, html) = get_text(
                &http,
                &format!("{}/activity?session={session}&txn={txn}", server.base_url),
            )
            .await;
            assert_eq!(status, StatusCode::OK);
            // The single Overview IA paints one typed event list. The dispatcher's own receipt above
            // owns the counts; the page's job is to show the real run as evidence in that list.
            let start = html
                .find(r#"<ol class="workspace-event-list""#)
                .expect("the workspace event list is drawn");
            let end = html[start..].find("</ol>").expect("the event list closes");
            let events = &html[start..start + end];
            assert!(
                events.contains(&format!(r#"data-txn="{txn}""#)),
                "{label}: the transaction is visible in the workspace feed: {events}"
            );
            assert!(
                events.contains(r#"data-evidence="tool">runs.exec<"#),
                "{label}: the run is shown as its own evidence row: {events}"
            );
            assert!(
                if refusals > 0 {
                    events.contains(r#"data-status="refused""#)
                } else {
                    events.contains(r#"data-status="failed""#)
                },
                "{label}: policy decides the row's status: {events}"
            );
            // The legacy effects sentence belongs to the removed ledger renderer, not to this page.
            assert!(
                !events.contains("processes ") && !events.contains("Observed in this window:"),
                "{label}: the Overview IA prints typed cards, not the legacy effects line: {events}"
            );
        }
    }
    #[tokio::test]
    async fn activity_closed_session_goal_is_unavailable() {
        let fixture = fixture("activity-closed-goal", Some(&token_hex()));
        let (app, txns) = fixture.app_and_txns();
        let http = client();
        let server = PanelServer::start(app).await;
        let mut mcp = McpClient::start(&server.base_url, &token_hex()).await;
        let created = mcp
            .call(
                "terminal.create",
                json!({"kind": "pty", "goal": "original session goal"}),
            )
            .await;
        let session = created["id"].as_str().unwrap();
        let begun = mcp
            .call(
                "txn.begin",
                json!({"session": session, "purpose": "retained purpose"}),
            )
            .await;
        let txn = begun["txn"].as_str().unwrap();
        mcp.call("terminal.write", json!({"id": session, "data": "\n"}))
            .await;
        let closed = mcp.call("terminal.close", json!({"id": session})).await;
        assert_eq!(closed["txn_aborted"], txn);
        let record = txns
            .get(&TxnId::new(txn))
            .expect("the aborted transaction is retained");
        assert_eq!(record.state(), TxnState::Aborted);
        assert_eq!(record.reason(), Some("the terminal session closed"));
        assert_eq!(
            record.goal_at_start().map(|goal| goal.text()),
            Some("original session goal")
        );

        let (status, html) = get_text(
            &http,
            &format!("{}/activity?session={session}&txn={txn}", server.base_url),
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        // A closed session's goal is not carried into the Overview summary; the aborted record's
        // purpose stays as the event's own evidence instead of a second ledger.
        let summary_at = html
            .find(r#"<div class="workspace-session-summary""#)
            .expect("the session summary is drawn");
        let summary_end = html[summary_at..]
            .find("</div>")
            .expect("the session summary closes");
        let summary = &html[summary_at..summary_at + summary_end];
        assert!(
            summary.contains(&format!("<h3>{session}</h3>")),
            "the closed session is still named: {summary}"
        );
        assert!(
            summary.contains(r#"class="workspace-goal none""#)
                && !summary.contains("original session goal")
                && !summary.contains("retained purpose"),
            "the goal the record no longer holds is not invented: {summary}"
        );
        let events_at = html
            .find(r#"<ol class="workspace-event-list""#)
            .expect("the workspace event list is drawn");
        let events_end = html[events_at..].find("</ol>").expect("the list closes");
        let events = &html[events_at..events_at + events_end];
        assert!(
            events.contains(&format!(r#"data-txn="{txn}""#)),
            "the session's aborted record remains among the events: {events}"
        );
        // The Overview IA bounds the event list to the newest window; the retained record itself is
        // the authority for the claim the removed ledger renderer used to print.
        assert_eq!(
            txns.get(&TxnId::new(txn))
                .expect("the aborted transaction is retained")
                .purpose(),
            "retained purpose",
            "the aborted record still carries its own claim"
        );
    }
    #[tokio::test]
    async fn activity_selects_session_with_newest_transaction_backed_machine_work() {
        let fixture = fixture("activity-machine-recency", None);
        let device = crate::mcp::DeviceServer::new(&fixture.config, terminal::Limits::default());
        let http = client();
        let server = PanelServer::start(activity_app(&fixture, &device)).await;
        let first = client_session_call(
            &device,
            "terminal.create",
            json!({"kind": "pty", "goal": "newest machine work"}),
        )
        .await;
        let first = first["id"].as_str().unwrap();
        let second = client_session_call(
            &device,
            "terminal.create",
            json!({"kind": "pty", "goal": "older terminal work"}),
        )
        .await;
        let second = second["id"].as_str().unwrap();
        let older = client_session_call(
            &device,
            "txn.begin",
            json!({"session": second, "purpose": "terminal work"}),
        )
        .await;
        let older = older["txn"].as_str().unwrap();
        client_session_call(&device, "terminal.read", json!({"id": second})).await;
        let newest = client_session_call(
            &device,
            "txn.begin",
            json!({"session": first, "purpose": "machine work"}),
        )
        .await;
        let newest = newest["txn"].as_str().unwrap();
        client_session_call(&device, "files.list", json!({"path": "", "txn": newest})).await;
        // An unrelated id/session-looking string in a run command cannot move it to session B.
        client_session_call(&device, "runs.exec", json!({"command": format!("echo id={second} session={second}"), "shell": true, "txn": newest})).await;
        let (_, working) = get_text(&http, &format!("{}/activity", server.base_url)).await;
        // The Overview IA marks the one selected session and shows its own goal in the summary.
        assert!(
            working.contains(&format!(
                r#"data-session="{first}" data-active-session="true""#
            )),
            "working selection: {working}"
        );
        assert!(
            working.contains("newest machine work") && !working.contains("older terminal work"),
            "the working record's goal is the summary: {working}"
        );

        client_session_call(&device, "txn.commit", json!({"txn": older})).await;
        client_session_call(&device, "txn.commit", json!({"txn": newest})).await;
        let (_, committed) = get_text(&http, &format!("{}/activity", server.base_url)).await;
        assert!(
            committed.contains(&format!(
                r#"data-session="{first}" data-active-session="true""#
            )),
            "closed transaction selection: {committed}"
        );
        assert!(
            committed.contains("newest machine work") && !committed.contains("older terminal work"),
            "the committed record's goal is the summary: {committed}"
        );
        // Exempt terminal operations still attribute their explicit session without a txn.
        client_session_call(
            &device,
            "terminal.goal",
            json!({"id": second, "action": "clear"}),
        )
        .await;
        let (_, terminal) = get_text(&http, &format!("{}/activity", server.base_url)).await;
        assert!(
            terminal.contains(&format!(
                r#"data-session="{second}" data-active-session="true""#
            )),
            "terminal fallback selects the session whose goal was cleared: {terminal}"
        );
        assert!(
            terminal.contains(r#"class="workspace-goal none""#)
                && terminal.contains("No goal set."),
            "a known goal cleared is shown as unset: {terminal}"
        );
    }
    #[tokio::test]
    async fn the_activity_page_ignores_a_theme_query() {
        let fixture = fixture("activity-one-palette", None);
        let client = client();
        let server = PanelServer::start(fixture.app()).await;

        let (status, plain) = get_text(&client, &format!("{}/activity", server.base_url)).await;
        assert_eq!(status, StatusCode::OK);

        let (status, asked) =
            get_text(&client, &format!("{}/activity?theme=dark", server.base_url)).await;
        assert_eq!(status, StatusCode::OK);
        // The page carries the second the device started, so two reads can straddle a second
        // boundary: compare everything else byte for byte.
        fn without_started_at(page: &str) -> String {
            const FIELD: &str = "\"startedAt\":\"";
            let mut out = String::with_capacity(page.len());
            let mut rest = page;
            while let Some(at) = rest.find(FIELD) {
                out.push_str(&rest[..at + FIELD.len()]);
                rest = &rest[at + FIELD.len()..];
                match rest.find('"') {
                    Some(end) => rest = &rest[end..],
                    None => break,
                }
            }
            out.push_str(rest);
            out
        }
        assert_eq!(
            without_started_at(&asked),
            without_started_at(&plain),
            "a theme query changes no byte of the page: the product has one palette"
        );
        assert!(
            !asked.contains("data-theme"),
            "the page declares no theme attribute"
        );
    }
    #[tokio::test]
    async fn the_activity_route_returns_the_newest_rows_without_a_cursor() {
        let fixture = fixture("activity-newest", None);
        let at = 1_761_566_400_000u64;
        let mut lines = Vec::with_capacity(120);
        for index in 1..=60u64 {
            let start = at + index * 1_000;
            lines.push(call_begin(index, start, "files.list", None));
            lines.push(call_end(index, start + 100, true, None));
        }
        write_audit(&fixture, &lines);
        let client = client();
        let server = PanelServer::start(fixture.app()).await;
        let token = served_token(&client, &server).await;

        // No cursor: the newest 50 rows by default, oldest first, and older rows remain.
        let (status, answer) = activity_query(&client, &server.base_url, &token, "").await;
        assert_eq!(status, StatusCode::OK);
        let rows = answer["rows"].as_array().expect("the answer carries rows");
        assert_eq!(rows.len(), 50, "the default page is 50 rows: {answer}");
        assert_eq!(
            rows[0]["id"], 11,
            "the newest window, still oldest first: {answer}"
        );
        assert_eq!(rows[49]["id"], 60, "{answer}");
        assert_eq!(answer["more"], true, "ten older rows remain");
        assert_eq!(
            answer["counts"]["total"], 60,
            "the counts cover the window, not the page"
        );

        // limit=0 clamps up to one row: the newest.
        let (status, one) = activity_query(&client, &server.base_url, &token, "?limit=0").await;
        assert_eq!(status, StatusCode::OK);
        let rows = one["rows"].as_array().expect("the answer carries rows");
        assert_eq!(rows.len(), 1, "{one}");
        assert_eq!(rows[0]["id"], 60, "the newest row: {one}");

        // limit=999 is bounded by this window's 60 rows; the 200 cap is unit-tested.
        let (status, all) = activity_query(&client, &server.base_url, &token, "?limit=999").await;
        assert_eq!(status, StatusCode::OK);
        let rows = all["rows"].as_array().expect("the answer carries rows");
        assert_eq!(rows.len(), 60, "{all}");
        assert_eq!(rows[0]["id"], 1, "{all}");
        assert_eq!(rows[59]["id"], 60, "{all}");
        assert_eq!(all["more"], false, "{all}");
    }
    #[test]
    fn ops_stream_opens_only_on_the_literal_on_and_e6_is_closed() {
        assert!(ops_stream_from(Some("on")));
        for value in [
            None,
            Some(""),
            Some("off"),
            Some("OFF"),
            Some("shadow"),
            Some("1"),
            Some("local"),
            Some("relay"),
            Some(" ON "),
            Some("ON"),
        ] {
            assert!(!ops_stream_from(value), "{value:?} must keep legacy bytes");
        }
        assert_eq!(OpsStreamMode::parse(Some("on")), OpsStreamMode::On);
        assert_eq!(OpsStreamMode::parse(Some("local")), OpsStreamMode::Local);
        assert_eq!(OpsStreamMode::parse(Some("relay")), OpsStreamMode::Relay);
        for value in [
            None,
            Some(""),
            Some("off"),
            Some("OFF"),
            Some("shadow"),
            Some("1"),
            Some(" ON "),
            Some("ON"),
        ] {
            assert_eq!(
                OpsStreamMode::parse(value),
                OpsStreamMode::Off,
                "{value:?} must be off"
            );
        }
        let (code, label) = activity::EMPTY_STATE_KEYS[5];
        assert_eq!(format!("{code}-{label}"), "E6-no-managed-chrome");
    }
    #[tokio::test]
    async fn the_activity_route_stays_bounded_and_resumes_at_its_cursor() {
        let _guard = OPS_ENV_LOCK.lock().await;
        let _env = OpsEnvGuard;
        std::env::set_var("SUMMRISE_OPS_STREAM", "on");

        let fixture = fixture("ops-activity-bounded", None);
        let at = 1_761_566_401_000;
        let mut lines = Vec::new();
        for id in 1..=3 {
            let mut begin = call_begin(id, at + id * 1_000, "runs.exec", Some("echo"));
            begin["call"] = json!(format!("call-{id}"));
            begin["txn"] = json!("txn-1");
            lines.push(begin);
            lines.push(call_end(id, at + id * 1_000 + 100, true, None));
        }
        write_audit(&fixture, &lines);
        let client = client();
        let server = PanelServer::start(fixture.app()).await;
        let token = served_token(&client, &server).await;
        let (status, _html) = get_text(&client, &format!("{}/activity", server.base_url)).await;
        assert_eq!(status, StatusCode::OK);
        // The Overview IA dropped the page's `data-boot`; the router's own boot is the cursor id.
        let boot = test_boot().to_string();
        let cursor = |seq: u64| format!("{boot}.{seq}");

        let (status, first) =
            activity_answer(&client, &server.base_url, &token, &cursor(0), 2).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(
            first["rows"].as_array().map(Vec::len),
            Some(2),
            "limit bounds new begins"
        );
        assert_eq!(first["more"], true);
        assert_eq!(first["rows"][0]["call"], json!("call-1"));
        assert_eq!(first["rows"][0]["txn"], json!("txn-1"));
        let next = first["next"].as_u64().expect("the page carries a cursor");

        let (status, second) =
            activity_answer(&client, &server.base_url, &token, &cursor(next), 2).await;
        assert_eq!(status, StatusCode::OK);
        let rows = second["rows"].as_array().expect("the resume carries rows");
        assert!(
            rows.iter().any(|row| row["call"] == json!("call-3")),
            "the third begin follows the cursor: {second}"
        );
        assert_eq!(
            rows.last().map(|row| row["call"].clone()),
            Some(json!("call-3"))
        );
        assert_eq!(second["more"], false);

        // A limit beyond the 200 cap is clamped, not refused; a cursor from another boot is a
        // fresh newest-window read, not an empty answer.
        let (status, capped) =
            activity_answer(&client, &server.base_url, &token, &cursor(0), 10_000).await;
        assert_eq!(status, StatusCode::OK);
        assert!(
            capped["rows"].as_array().expect("rows").len() <= activity::MAX_ROWS,
            "the 200-row cap holds"
        );
        let stale_boot = boot.parse::<u64>().expect("a decimal boot id") + 1;
        let (status, stale) = activity_answer(
            &client,
            &server.base_url,
            &token,
            &format!("{stale_boot}.0"),
            2,
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        assert!(!stale["rows"].as_array().expect("rows").is_empty());
    }
    #[tokio::test]
    async fn the_journal_read_seam_is_bounded_pages_and_stays_backward_compatible() {
        let _guard = OPS_ENV_LOCK.lock().await;
        let fixture = fixture("ops-journal-read", None);
        let bus = Arc::new(
            summrise_bus::Bus::open(fixture.config.data.join("journal"))
                .expect("the journal opens"),
        );
        for (kind, call) in [
            ("call.started", Some("call-1")),
            ("call.finished", Some("call-1")),
        ] {
            bus.publish_traced(
                summrise_bus::Plane::Control,
                kind,
                None,
                call,
                json!({ "tool": "runs.exec", "door": "console", "ok": true }),
            )
            .expect("the journal row is published");
        }
        bus.publish("device.started", json!({ "port": 18_080 }))
            .expect("a third, untraced row is published");

        let client = client();
        let server = PanelServer::start(fixture.app_with_bus(Some(Arc::clone(&bus)))).await;
        let token = served_token(&client, &server).await;
        let url = |query: &str| format!("{}/journal/read{query}", server.base_url);

        // Off (the default): the capability's window document is relayed unchanged.
        let response = client
            .get(url("?limit=2"))
            .header("x-summrise-panel", &token)
            .send()
            .await
            .expect("the seam answers");
        assert_eq!(response.status(), StatusCode::OK);
        let first: Value = serde_json::from_str(&response.text().await.unwrap()).unwrap();
        assert_eq!(first["journal"], true);
        assert_eq!(first["rows"].as_array().map(Vec::len), Some(2));
        assert_eq!(first["more"], true);
        assert!(first["rows"][0].get("call").is_none(), "off adds no field");
        assert!(first["oldest_seq"].as_u64().is_some_and(|seq| seq >= 1));

        let before = first["rows"][1]["seq"].as_u64().expect("a row has a seq");
        let response = client
            .get(url(&format!("?before={before}&limit=2")))
            .header("x-summrise-panel", &token)
            .send()
            .await
            .expect("the older page answers");
        let older_status = response.status();
        let older: Value = serde_json::from_str(&response.text().await.unwrap()).unwrap();
        assert_eq!(older_status, StatusCode::OK);
        assert!(
            older["rows"]
                .as_array()
                .expect("rows")
                .iter()
                .all(|row| row["seq"].as_u64() < Some(before)),
            "before is an exclusive cursor"
        );

        for query in ["?limit=0", "?limit=201", "?before=0", "?before=abc"] {
            let response = client
                .get(url(query))
                .header("x-summrise-panel", &token)
                .send()
                .await
                .expect("the refusal answers");
            let status = response.status();
            let text = response.text().await.unwrap();
            assert_eq!(status, StatusCode::BAD_REQUEST, "{query}: {text}");
            let error: Value = serde_json::from_str(&text).expect("the refusal is JSON");
            assert!(error.get("error").is_some(), "{query}: {text}");
        }

        // On: the canonical `call` key is projected from the row's own trace, additively.
        std::env::set_var("SUMMRISE_OPS_STREAM", "on");
        let _env = OpsEnvGuard;
        let response = client
            .get(url("?limit=2"))
            .header("x-summrise-panel", &token)
            .send()
            .await
            .expect("the seam answers");
        let on: Value = serde_json::from_str(&response.text().await.unwrap()).unwrap();
        assert_eq!(on["rows"][0]["call"], on["rows"][0]["trace"]);
        assert_eq!(on["rows"][0]["type"], first["rows"][0]["type"]);
    }
    #[tokio::test]
    async fn the_ops_frame_route_is_registered_and_dispatches_the_e6_empty_state() {
        let fixture = fixture("ops-frame-route", None);
        let client = client();
        let server = PanelServer::start(fixture.app()).await;
        let token = served_token(&client, &server).await;

        let anonymous = client
            .get(format!("{}/ops/frame", server.base_url))
            .send()
            .await
            .expect("the route is registered");
        assert_eq!(anonymous.status(), StatusCode::FORBIDDEN);

        let response = client
            .get(format!("{}/ops/frame", server.base_url))
            .header("x-summrise-panel", &token)
            .send()
            .await
            .expect("the route dispatches");
        assert_eq!(response.status(), StatusCode::SERVICE_UNAVAILABLE);
        let body: Value = serde_json::from_str(&response.text().await.unwrap()).unwrap();
        assert_eq!(body["error"], json!("E6-no-managed-chrome"));
        assert!(body["detail"]
            .as_str()
            .is_some_and(|detail| detail.contains("no-managed-chrome")));
    }
    #[tokio::test]
    async fn the_ops_frames_route_is_503_when_the_flag_is_off_and_open_when_local() {
        let _guard = OPS_ENV_LOCK.lock().await;
        // The flag is process-wide and this test flips it repeatedly; the guard restores it on
        // unwind too, so a failed assertion cannot leak `SUMMRISE_OPS_STREAM` into later tests.
        // Declared after `_guard`, it drops before the lock is released.
        let _env = OpsEnvGuard;
        let fixture = fixture("ops-frames-route", None);
        let client = client();
        let server = PanelServer::start(fixture.app()).await;
        let token = served_token(&client, &server).await;

        // Neither this boot's panel token nor a verifiable console grant: refused before the
        // stream flag is consulted, with the same generic answer whichever check failed.
        let anonymous = client
            .get(format!("{}/ops/frames?target=t1", server.base_url))
            .send()
            .await
            .expect("the route is registered");
        assert_eq!(anonymous.status(), StatusCode::FORBIDDEN);
        let body: Value = serde_json::from_str(&anonymous.text().await.unwrap()).unwrap();
        assert_eq!(body["error"], json!("unauthorized"));
        let unverifiable = client
            .get(format!("{}/ops/frames?target=t1", server.base_url))
            .header("x-summrise-console-grant", "{}")
            .send()
            .await
            .expect("the route is registered");
        assert_eq!(unverifiable.status(), StatusCode::FORBIDDEN);

        std::env::set_var("SUMMRISE_OPS_STREAM", "off");
        let off = client
            .get(format!("{}/ops/frames?target=t1", server.base_url))
            .header("x-summrise-panel", &token)
            .send()
            .await
            .expect("the route is registered");
        assert_eq!(off.status(), StatusCode::SERVICE_UNAVAILABLE);
        let body: Value = serde_json::from_str(&off.text().await.unwrap()).unwrap();
        assert_eq!(body["error"], json!("ops_disabled"));

        // `shadow`, `OFF` and malformed values are the same off state; `relay` is out of O1 and
        // changes none of this route's bytes.
        for value in ["OFF", "shadow", "", " LOCAL ", "ON", "bogus", "relay=local"] {
            std::env::set_var("SUMMRISE_OPS_STREAM", value);
            let refused = client
                .get(format!("{}/ops/frames?target=t1", server.base_url))
                .header("x-summrise-panel", &token)
                .send()
                .await
                .expect("the off-class answer");
            assert_eq!(refused.status(), StatusCode::SERVICE_UNAVAILABLE, "{value}");
            let body: Value = serde_json::from_str(&refused.text().await.unwrap()).unwrap();
            assert_eq!(body["error"], json!("ops_disabled"), "{value}");
        }

        std::env::set_var("SUMMRISE_OPS_STREAM", "local");
        let on = client
            .get(format!("{}/ops/frames?target=t1", server.base_url))
            .header("x-summrise-panel", &token)
            .send()
            .await
            .expect("the route dispatches");
        assert_eq!(on.status(), StatusCode::NOT_IMPLEMENTED);
        let body: Value = serde_json::from_str(&on.text().await.unwrap()).unwrap();
        assert_eq!(body["error"], json!("upgrade_required"));
        std::env::remove_var("SUMMRISE_OPS_STREAM");
    }
    /// The off-path invariant, at the route boundary: every off-class flag value returns the same
    /// byte string as an unset flag, and no additive key appears even when the audit carries one.
    #[tokio::test]
    async fn legacy_activity_bytes_are_unchanged_when_the_flag_is_off() {
        let _guard = OPS_ENV_LOCK.lock().await;
        let _env = OpsEnvGuard;
        let client = client();
        let at = 1_761_566_401_000;
        let mut stamped = call_begin(1, at, "runs.exec", Some("echo one"));
        stamped["run"] = json!("device-1:panel:1:1");
        stamped["call"] = json!("call-1");
        stamped["txn"] = json!("txn-1");
        stamped["token_id"] = json!("token-1");

        let answer = |idx: usize, value: Option<&str>| {
            let value = value.map(str::to_owned);
            let stamped = stamped.clone();
            let client = client.clone();
            async move {
                match value.as_deref() {
                    Some(value) => std::env::set_var("SUMMRISE_OPS_STREAM", value),
                    None => std::env::remove_var("SUMMRISE_OPS_STREAM"),
                }
                let label = format!("ops-legacy-bytes-{idx}");
                let fixture = fixture(&label, None);
                write_audit(&fixture, &[stamped, call_end(1, at + 100, true, None)]);
                let server = PanelServer::start(fixture.app()).await;
                let token = served_token(&client, &server).await;
                let response = client
                    .get(format!("{}/api/activity?limit=50", server.base_url))
                    .header("x-summrise-panel", &token)
                    .send()
                    .await
                    .expect("the activity route answers");
                assert_eq!(response.status(), StatusCode::OK);
                response.text().await.expect("the answer is text")
            }
        };

        let baseline = answer(0, None).await;
        let baseline_json: Value = serde_json::from_str(&baseline).expect("baseline is JSON");
        for key in OPS_ROW_KEYS {
            assert!(
                baseline_json["rows"][0].get(key).is_none(),
                "unset hides {key}"
            );
        }
        for (idx, value) in ["off", "OFF", "shadow", "", "local", "relay", "ON", "bogus"]
            .into_iter()
            .enumerate()
        {
            let text = answer(idx + 1, Some(value)).await;
            assert_eq!(text, baseline, "{value:?} must return the legacy bytes");
        }
    }
    /// The reconciliation default: `local` mounts the ops workspace on the web side, but the
    /// device's additive wire keys stay literal-`on` only. A `local` answer must be the exact
    /// pre-M0 byte string even when the audit rows carry every additive key.
    #[test]
    fn local_does_not_add_wire_keys() {
        let at = 1_761_566_401_000;
        let traced = [
            call_begin(1, at, "runs.exec", Some("echo one")),
            call_end(1, at + 100, true, Some("run-1")),
        ];
        let mut stamped = traced.clone();
        stamped[0]["run"] = json!("device-1:panel:1:1");
        stamped[0]["call"] = json!("call-1");
        stamped[0]["txn"] = json!("txn-1");
        stamped[0]["token_id"] = json!("token-1");
        let page = |lines: &[Value]| {
            let rows = activity::rows(lines, at + 500, 7);
            activity::page_of(&rows, None, 50, 7, false)
        };
        let legacy_text =
            serde_json::to_string(&page(&traced)).expect("the pre-M0 serializer's bytes");
        let local_text = ops_wire_json(&page(&stamped), ops_stream_from(Some("local")));
        assert_eq!(local_text, legacy_text, "local adds no wire key");
        let local: Value = serde_json::from_str(&local_text).expect("local is JSON");
        for key in OPS_ROW_KEYS {
            assert!(local["rows"][0].get(key).is_none(), "local hides {key}");
        }
        let mode = OpsStreamMode::parse(Some("local"));
        assert!(mode.opens_frames(), "local opens the frame plane");
        assert!(!mode.opens_wire_keys(), "local never opens wire keys");
    }
    #[test]
    fn the_off_projection_removes_only_the_four_additive_row_keys() {
        let at = 1_761_566_401_000;
        let traced = [
            call_begin(1, at, "runs.exec", Some("echo one")),
            call_end(1, at + 100, true, Some("run-1")),
        ];
        let mut stamped = traced.clone();
        stamped[0]["run"] = json!("device-1:panel:1:1");
        stamped[0]["call"] = json!("call-1");
        stamped[0]["txn"] = json!("txn-1");
        stamped[0]["token_id"] = json!("token-1");

        let page = |lines: &[Value]| {
            let rows = activity::rows(lines, at + 500, 7);
            activity::page_of(&rows, None, 50, 7, false)
        };
        let on_text = ops_wire_json(&page(&stamped), true);
        let on: Value = serde_json::from_str(&on_text).expect("on is JSON");
        let row = &on["rows"][0];
        assert_eq!(row["run"], json!("device-1:panel:1:1"));
        assert_eq!(row["call"], json!("call-1"));
        assert_eq!(row["txn"], json!("txn-1"));
        assert_eq!(row["actor"]["token_id"], json!("token-1"));

        let off_text = ops_wire_json(&page(&stamped), false);
        let off: Value = serde_json::from_str(&off_text).expect("off is JSON");
        let off_row = &off["rows"][0];
        for key in OPS_ROW_KEYS {
            assert!(off_row.get(key).is_none(), "off removes {key}: {off}");
        }
        // The exact pre-M0 bytes, not just the same JSON with sorted keys: a legacy line of the
        // same call projects identically with the gate either way, and the off projection of the
        // traced line equals those bytes.
        let legacy_text = ops_wire_json(&page(&traced), true);
        assert_eq!(
            off_text, legacy_text,
            "off is byte-identical to the legacy answer"
        );
        assert_eq!(
            ops_wire_json(&page(&traced), false),
            legacy_text,
            "a legacy line is unaffected by the gate"
        );
        assert_eq!(
            legacy_text,
            serde_json::to_string(&page(&traced)).expect("the old serializer"),
            "the projection keeps the old serializer's field order"
        );
    }
    #[test]
    fn the_frame_plane_opens_on_every_rollout_stage_but_not_when_off() {
        for value in ["on", "local", "relay"] {
            assert!(
                ops_frames_enabled_for(Some(value)),
                "{value} must open frames"
            );
            assert!(
                OpsStreamMode::parse(Some(value)).opens_frames(),
                "{value} must open frames through the mode"
            );
        }
        for value in [
            None,
            Some(""),
            Some("off"),
            Some("OFF"),
            Some("shadow"),
            Some("1"),
            Some(" LOCAL "),
            Some("ON"),
        ] {
            assert!(!ops_frames_enabled_for(value), "{value:?} must stay off");
            assert!(
                !OpsStreamMode::parse(value).opens_frames(),
                "{value:?} must stay off through the mode"
            );
        }
    }
}
