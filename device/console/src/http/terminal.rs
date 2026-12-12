//! The terminal stream: `GET /terminal/:device/:session/stream`, the SSE pump over
//! `terminal.read`, its open-stream pool, and the device-follow subscription path.
//!
//! Split from `http.rs` as one contiguous cluster (the terminal capability): the refused-call
//! sentence, the one-tool relay the stream and the pool share, the stream cap, and the two ways a
//! stream is served (the parked-read pump, and the subscription a device that advertises
//! `terminal.stream` is followed by). The router in `http.rs` still owns the path registration;
//! this module owns only the handler bodies and their wire shapes. Its reach into the parent is
//! read-only plus the shared seams every operator route uses: `AppState` and the
//! `OperatorSession` gate, `ApiError`, the relay's identity shape, and the audit/address helpers a
//! refusal records.

use std::convert::Infallible;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use axum::extract::{Path, Query, State};
use axum::http::{header, HeaderValue, StatusCode};
use axum::response::sse::{Event, KeepAlive, Sse};
use axum::response::{IntoResponse, Response};
use axum::Json;
use serde::Deserialize;
use serde_json::{json, Value};

use crate::audit::Caller;
use crate::channels::{Reply, RequestAuth, StreamDenied};
use crate::workspace::WS_STREAM_DENIED;

use super::{
    audit_device_id, operator_scope, owned_address, proxy_reply, tag_request, workspace, ApiError,
    AppState, CallIdentity, OperatorSession,
};

fn terminal_refusal(status: StatusCode, message: &str) -> Response {
    (status, Json(json!({ "error": message }))).into_response()
}

/// The sentence a refused [`device_tool`] carried, for the terminal stream's `fault` event.
async fn refusal_sentence(response: Response) -> String {
    let (_, body) = response.into_parts();
    let Ok(bytes) = axum::body::to_bytes(body, 64 * 1024).await else {
        return "the device refused the call".to_owned();
    };
    let value: Value = serde_json::from_slice(&bytes).unwrap_or(Value::Null);
    value
        .get("error")
        .and_then(Value::as_str)
        .map(str::to_owned)
        .unwrap_or_else(|| "the device refused the call".to_owned())
}

/// One tool call on the operator's own authority, relayed through the device's channel.
///
/// The console session is the credential — the same rule `/mcp` follows: a signed-in operator may
/// use every tool on the named device, destructive ones included. The device's answer is the tool's
/// own text; this function returns it unchanged so a refusal keeps its sentence.
async fn device_tool(
    app: &AppState,
    device_id: &str,
    tool: &str,
    arguments: Value,
    poll: bool,
) -> Result<String, Box<Response>> {
    let scope = crate::channels::TokenScope {
        token_id: "operator".to_owned(),
        device_id: device_id.to_owned(),
        scopes: vec!["*".to_owned()],
        allow_destructive: true,
        expires_at_ms: None,
        claims: None,
    };
    let request = json!({
        "jsonrpc": "2.0",
        "id": 1,
        "method": "tools/call",
        "params": { "name": tool, "arguments": arguments },
    });
    let reply = match proxy_reply(
        app,
        device_id,
        &RequestAuth::Token(&scope),
        CallIdentity {
            caller: Caller::Console,
            token_id: None,
            poll,
            // The page's own terminal stream: a person watching a session, so the console opens
            // the session's transaction if it has none.
            auto_txn: true,
        },
        request,
        StatusCode::BAD_REQUEST,
        None,
    )
    .await
    {
        Ok(reply) => reply,
        Err(response) => return Err(response),
    };
    let result = match reply {
        Reply::Result(result) => result,
        Reply::Error(error) => {
            // The device wraps its answer in the JSON-RPC envelope it would send an MCP client
            // (`{"jsonrpc","id","error":{...}}`), so the sentence is one level deeper.
            let sentence = error
                .get("error")
                .and_then(|body| body.get("message"))
                .and_then(Value::as_str)
                .map(str::to_owned)
                .unwrap_or_else(|| error.to_string());
            return Err(Box::new(terminal_refusal(
                StatusCode::BAD_GATEWAY,
                &sentence,
            )));
        }
    };
    // The device's `result` is the JSON-RPC envelope it would send an MCP client, not the bare
    // `{content, isError}`: the tool's text sits under `result.result.content`.
    let body = result.get("result").unwrap_or(&result);
    let text = body
        .get("content")
        .and_then(Value::as_array)
        .and_then(|content| content.first())
        .and_then(|item| item.get("text"))
        .and_then(Value::as_str)
        .unwrap_or_default();
    if body
        .get("isError")
        .and_then(Value::as_bool)
        .unwrap_or(false)
    {
        return Err(Box::new(terminal_refusal(StatusCode::BAD_GATEWAY, text)));
    }
    Ok(text.to_owned())
}

/// One `terminal.*` call, whose answer is the tool's JSON text.
async fn terminal_tool(
    app: &AppState,
    device_id: &str,
    tool: &str,
    arguments: Value,
    poll: bool,
) -> Result<Value, Box<Response>> {
    let text = device_tool(app, device_id, tool, arguments, poll).await?;
    serde_json::from_str(&text).map_err(|_| {
        Box::new(terminal_refusal(
            StatusCode::BAD_GATEWAY,
            "the device's answer was not JSON",
        ))
    })
}

/// Whether a device-supplied id is one shape an id may have: a path segment, not a path.
///
/// The page encodes ids into its own request paths, but the console is the one holding the
/// credential, so it refuses what it would never have produced: `session-3`, `5F61…` and the like.
fn as_session_id(raw: &str) -> Option<&str> {
    let valid = !raw.is_empty()
        && raw.len() <= 64
        && raw
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_');
    valid.then_some(raw)
}

// ---- one open stream per terminal ---------------------------------------------------------------

/// How many terminal streams one console carries at once.
///
/// A stream is a parked `terminal.read` and one HTTP connection; the cap is what keeps a page that
/// reloads in a loop, or a dozen browser tabs, from parking a hundred device reads at once.
pub(crate) const MAX_TERMINAL_STREAMS: usize = 64;

/// How long one stream's device read parks before its answer comes back empty.
///
/// It has to fit inside [`crate::channels::REPLY_TIMEOUT`] (30 s) or every quiet stream would turn
/// into a 504 the moment the device went quiet; 20 s leaves the channel time to answer.
const TERMINAL_STREAM_WAIT_MS: u64 = 20_000;

/// The pause between reads for a device older than `wait_ms`.
///
/// A read with no wait returns whatever is buffered and returns at once, so a stream against such a
/// device would spin; this is the page's old 250 ms poll, tightened because the console — not a
/// browser over a WAN — is the caller.
const TERMINAL_STREAM_GAP: Duration = Duration::from_millis(120);

/// The live terminal streams, process-wide. A slot is held by the stream itself and released when
/// the client disconnects or the session ends.
static TERMINAL_STREAMS: AtomicUsize = AtomicUsize::new(0);

/// A slot in the stream pool, released on drop.
struct StreamSlot;

impl StreamSlot {
    fn acquire() -> Option<Self> {
        let previous = TERMINAL_STREAMS.fetch_add(1, Ordering::SeqCst);
        if previous < MAX_TERMINAL_STREAMS {
            Some(Self)
        } else {
            TERMINAL_STREAMS.fetch_sub(1, Ordering::SeqCst);
            None
        }
    }
}

impl Drop for StreamSlot {
    fn drop(&mut self) {
        TERMINAL_STREAMS.fetch_sub(1, Ordering::SeqCst);
    }
}

/// `GET /terminal/:device/:session/stream?from=N`: the session's output as server-sent events.
///
/// Three events cross it. `output` carries the bytes since the cursor, exactly what `terminal.read`
/// answered; `end` says the session ended (with the device's exit facts when it gave them); `fault`
/// carries the sentence a refused read produced, which is the same one the page showed when a poll
/// failed. A stream that ends without `end` is the link, not the session, and the page reconnects
/// from its cursor.
///
/// **THE CURSOR IS THE PAGE'S**, not the console's: `from` is where its xterm's output ends, so a
/// reconnect after a dropped connection replays only what was missed and never duplicates a byte.
pub(super) async fn terminal_stream(
    State(app): State<AppState>,
    session: OperatorSession,
    Path((device_id, session_id)): Path<(String, String)>,
    Query(query): Query<TerminalStreamQuery>,
) -> Response {
    if let Err(error) = workspace::require_operator(&app, &session.principal).await {
        return error.into_response();
    }
    let Some(session_id) = as_session_id(&session_id) else {
        return (
            StatusCode::BAD_REQUEST,
            "a session id is letters, digits, - and _",
        )
            .into_response();
    };
    if let Err(error) = owned_address(&app, &device_id, WS_STREAM_DENIED) {
        return app
            .deny_from(
                Some(Caller::Console),
                audit_device_id(&device_id).as_deref(),
                error,
            )
            .await
            .into_response();
    }
    let Some(slot) = StreamSlot::acquire() else {
        return (
            StatusCode::SERVICE_UNAVAILABLE,
            [(header::RETRY_AFTER, HeaderValue::from_static("2"))],
            "too many terminal streams are open",
        )
            .into_response();
    };

    // **A DEVICE THAT CAN STREAM IS FOLLOWED, NOT POLLED.** The capability is advertised in its host
    // frame; a device that does not name it answers no subscribe frame at all, so the console would
    // wait out its reply bound on every attach. Without the capability, the parked-read pump below is
    // the stream, and the page cannot tell the two apart.
    if app.channels.has_cap(&device_id, "terminal.stream") {
        let scope = operator_scope(&device_id);
        let mut read = json!({
            "jsonrpc": "2.0",
            "id": 1,
            "method": "tools/call",
            "params": {
                "name": "terminal.read",
                "arguments": { "id": session_id, "cursor": query.from },
            },
        });
        // The subscribe's one audited read is a call like any other: it rides the session's
        // transaction, its trace goes on the frame so the device's journal pair names it, and the
        // relay drops that pair rather than drawing the console's own read twice. A begin that
        // cannot be had falls through to the parked-read pump, which surfaces the same sentence.
        if tag_request(&app, &device_id, &mut read, true).await.is_ok() {
            let trace = app.channels.mint_trace();
            match app
                .channels
                .subscribe_for(
                    &device_id,
                    session_id,
                    query.from,
                    read,
                    &RequestAuth::Token(&scope),
                    &trace,
                    &app.principal().workspace,
                )
                .await
            {
                Ok((sub, stream, ack)) => {
                    // A tool-level refusal (the transaction was refused) is not a stream: stop the
                    // follow and let the pump answer with the device's sentence.
                    if !stream_ack_refused(&ack) {
                        return subscription_stream(app, device_id, sub, stream, ack, slot);
                    }
                    app.channels.unsubscribe(&device_id, sub);
                    drop(stream);
                }
                // A cross-workspace cursor is refused before any frame is queued: only the wire
                // code crosses. A transport failure still falls through to the parked-read pump.
                Err(StreamDenied::WorkspaceDenied(code)) => {
                    return ApiError::forbidden(code).into_response()
                }
                Err(StreamDenied::Request(_)) => {}
            }
        }
    }

    let state = TerminalStreamState {
        app,
        device: device_id,
        session: session_id.to_owned(),
        cursor: query.from,
        wait: true,
        done: false,
        _slot: slot,
    };
    // `unfold` is the loop: one item per event, and the state carries the cursor (and the slot)
    // from one item to the next. Nothing is written to the device here that the page could not have
    // asked for with `terminal.read` — the read, its authorization and its audit are the same ones.
    let events = futures_util::stream::unfold(state, |mut state| async move {
        loop {
            if state.done {
                return None;
            }
            let mut arguments = json!({ "id": state.session, "cursor": state.cursor });
            if state.wait {
                arguments["wait_ms"] = json!(TERMINAL_STREAM_WAIT_MS);
            }
            match terminal_tool(&state.app, &state.device, "terminal.read", arguments, true).await {
                Ok(answer) => {
                    if let Some(next) = answer.get("cursor").and_then(Value::as_u64) {
                        state.cursor = next;
                    }
                    let data = answer
                        .get("data")
                        .and_then(Value::as_str)
                        .unwrap_or_default()
                        .to_owned();
                    if !data.is_empty() {
                        let payload = json!({ "data": data, "cursor": state.cursor });
                        return Some((
                            Ok::<Event, Infallible>(
                                Event::default().event("output").data(payload.to_string()),
                            ),
                            state,
                        ));
                    }
                    if answer.get("alive").and_then(Value::as_bool) == Some(false) {
                        let payload = json!({
                            "cursor": state.cursor,
                            "exit_code": answer.get("exit_code").cloned().unwrap_or(Value::Null),
                            "signal": answer.get("signal").cloned().unwrap_or(Value::Null),
                        });
                        state.done = true;
                        return Some((
                            Ok(Event::default().event("end").data(payload.to_string())),
                            state,
                        ));
                    }
                    if !state.wait {
                        // No wait field was accepted, so the read returned at once and empty.
                        tokio::time::sleep(TERMINAL_STREAM_GAP).await;
                    }
                }
                Err(response) => {
                    let status = response.status();
                    let sentence = refusal_sentence(*response).await;
                    // A device from before `wait_ms`: drop the field once and keep the stream, the
                    // same fallback the page made when it was the one calling `terminal.read`.
                    if state.wait && refuses_wait_ms(&sentence) {
                        state.wait = false;
                        continue;
                    }
                    let payload = json!({ "sentence": sentence, "status": status.as_u16() });
                    state.done = true;
                    return Some((
                        Ok(Event::default().event("fault").data(payload.to_string())),
                        state,
                    ));
                }
            }
        }
    });

    let mut response = Sse::new(events)
        .keep_alive(KeepAlive::default().interval(Duration::from_secs(15)))
        .into_response();
    // A reverse proxy that buffers would hold every event until the stream ended, which is the one
    // way this route could be worse than the polling it replaces. `no-store` (the console's
    // middleware) is not enough: nginx honors this header and nothing else.
    response
        .headers_mut()
        .insert("x-accel-buffering", HeaderValue::from_static("no"));
    response
}

/// The stream's one query parameter.
#[derive(Deserialize)]
pub(super) struct TerminalStreamQuery {
    /// The byte offset the page's terminal already shows; a reconnect resumes there.
    #[serde(default)]
    from: u64,
}

/// The cursor and the slot, carried from one event to the next.
struct TerminalStreamState {
    app: AppState,
    device: String,
    session: String,
    cursor: u64,
    /// Whether the device accepts `wait_ms`; a refusal switches this off for the stream's life.
    wait: bool,
    /// Set once a terminal event has been produced, so the next poll of the stream ends it.
    done: bool,
    /// Released when the stream is dropped.
    _slot: StreamSlot,
}

/// One terminal stream streamed by the device: the ack already in hand, then pushed frames.
struct TerminalSubscription {
    app: AppState,
    device: String,
    sub: u64,
    /// The pushed frames, in order.
    stream: tokio::sync::mpsc::Receiver<Value>,
    /// The ack's read, consumed as the stream's first frame.
    first: Option<Value>,
    done: bool,
    /// Released when the stream is dropped, after the subscription is stopped.
    _slot: StreamSlot,
}

impl Drop for TerminalSubscription {
    fn drop(&mut self) {
        // The page went away (or the session ended): stop the device following, and drop the sink
        // so any frame already in flight is discarded instead of queued for nobody.
        self.app.channels.unsubscribe(&self.device, self.sub);
    }
}

/// Serve a subscribed terminal as SSE.
fn subscription_stream(
    app: AppState,
    device: String,
    sub: u64,
    stream: tokio::sync::mpsc::Receiver<Value>,
    ack: Reply,
    slot: StreamSlot,
) -> Response {
    let first = match &ack {
        Reply::Result(result) => result_answer(result),
        // A refused subscribe is the same sentence a refused read showed; there is no stream to
        // serve, so the connection carries the fault and ends.
        Reply::Error(error) => Some(json!({ "error": reply_error_sentence(error) })),
    };
    let state = TerminalSubscription {
        app,
        device,
        sub,
        stream,
        first,
        done: false,
        _slot: slot,
    };
    let events = futures_util::stream::unfold(state, |mut state| async move {
        loop {
            if state.done {
                return None;
            }
            // The ack is the read the device already answered; every later frame is pushed. A quiet
            // follow pushes nothing, so a receive that finds no frame is the one true end.
            let frame = match state.first.take() {
                Some(frame) => frame,
                None => match state.stream.recv().await {
                    Some(frame) => frame,
                    None => return None,
                },
            };
            match frame_step(&frame) {
                FrameStep::Send(event) => return Some((Ok::<Event, Infallible>(event), state)),
                FrameStep::Last(event) => {
                    state.done = true;
                    return Some((Ok::<Event, Infallible>(event), state));
                }
                // An empty read that is still alive is not an end: wait for the next frame.
                FrameStep::Skip => {}
            }
        }
    });
    let mut response = Sse::new(events)
        .keep_alive(KeepAlive::default().interval(Duration::from_secs(15)))
        .into_response();
    response
        .headers_mut()
        .insert("x-accel-buffering", HeaderValue::from_static("no"));
    response
}

/// What one frame from a subscribed device contributes to the stream.
enum FrameStep {
    /// Send this event and keep following.
    Send(Event),
    /// Send this event and end the stream: an `end` or a `fault`.
    Last(Event),
    /// An empty read that is still alive: no event; wait for the next frame.
    Skip,
}

/// One frame from the device as the stream's next step.
///
/// A pushed `error` is the follow's fault; every other frame is the read-shaped answer the ack and
/// the pushes share.
fn frame_step(frame: &Value) -> FrameStep {
    if let Some(sentence) = frame.get("error").and_then(Value::as_str) {
        let payload = json!({ "sentence": sentence, "status": 502 });
        return FrameStep::Last(Event::default().event("fault").data(payload.to_string()));
    }
    read_event(frame)
}

/// One read-shaped answer (`{data, cursor, alive, exit_code, signal}`) as the stream's next step.
///
/// **An empty read that is still alive is not an end.** The subscription's ack for an up-to-date
/// cursor is exactly that frame — and the device sends no frame at all for a quiet follow — so it
/// is [`FrameStep::Skip`]; only `alive: false` ends the session.
fn read_event(answer: &Value) -> FrameStep {
    let cursor = answer.get("cursor").and_then(Value::as_u64);
    let data = answer
        .get("data")
        .and_then(Value::as_str)
        .unwrap_or_default();
    if !data.is_empty() {
        let payload = json!({ "data": data, "cursor": cursor });
        return FrameStep::Send(Event::default().event("output").data(payload.to_string()));
    }
    if answer.get("alive").and_then(Value::as_bool) == Some(false) {
        let payload = json!({
            "cursor": cursor,
            "exit_code": answer.get("exit_code").cloned().unwrap_or(Value::Null),
            "signal": answer.get("signal").cloned().unwrap_or(Value::Null),
        });
        return FrameStep::Last(Event::default().event("end").data(payload.to_string()));
    }
    FrameStep::Skip
}

/// The read answer inside one MCP tool result.
///
/// A device wraps its answer in the JSON-RPC envelope it would send an MCP client, so the tool's
/// text sits under `result.result.content`; a bare `{content, isError}` is accepted too.
fn result_answer(result: &Value) -> Option<Value> {
    let body = result.get("result").unwrap_or(result);
    let text = body
        .get("content")?
        .as_array()?
        .first()?
        .get("text")?
        .as_str()?;
    serde_json::from_str(text).ok()
}

/// Whether a subscription's ack is a tool-level refusal rather than a read.
///
/// A device that refuses the follow's `terminal.read` (a missing transaction, a dead session)
/// answers with MCP's `isError` result; there is no stream behind it, so the pump answers instead.
fn stream_ack_refused(ack: &Reply) -> bool {
    let Reply::Result(result) = ack else {
        return false;
    };
    result
        .get("result")
        .unwrap_or(result)
        .get("isError")
        .and_then(Value::as_bool)
        == Some(true)
}

/// The sentence inside a device's JSON-RPC error envelope.
fn reply_error_sentence(error: &Value) -> String {
    error
        .get("error")
        .and_then(|body| body.get("message"))
        .and_then(Value::as_str)
        .map(str::to_owned)
        .unwrap_or_else(|| error.to_string())
}

/// Whether a refusal is the device not knowing `wait_ms`, which is a version fact, not a fault.
fn refuses_wait_ms(sentence: &str) -> bool {
    let lower = sentence.to_ascii_lowercase();
    [
        "wait_ms",
        "unknown field",
        "unknown argument",
        "additional propert",
        "input schema",
    ]
    .iter()
    .any(|needle| lower.contains(needle))
}
