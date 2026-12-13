//! The stream half of the entry door (C3-4/N2): opening one inner stream and carrying it.
//!
//! `stream_request` opens one stream through `stream_dispatch`, writes the one `entry_route`
//! row, and turns the inner body into bounded `entry.stream.v1` frames; `frames_stream` is the
//! `/ops/frames` branch that reads the frame hub; `stream_up_receive` is the upstream arm that
//! judges one frame and forwards at most once. The http dispatch and the bootstrap operations
//! stay in [`super`].

use std::sync::Arc;

use axum::body::Body;
use axum::http::{HeaderName, HeaderValue, Method, Request, StatusCode};
use axum::Router;
use futures_util::StreamExt as _;
use serde_json::Value;
use summrise_protocol::{
    EntryCall, EntryCallError, EntryReply, EntryStreamFrame, EntryStreamUp, StreamKind,
    ENTRY_CALL_VERSION,
};
use tower::ServiceExt as _;

use crate::http::AppState;

use super::http_dispatch::{audit_http_dispatch, base64_encode, http_header_forwarded};
use super::{verify_assertion, EntryStreamSink, FeedKey};

/// What opening one stream settled: the inner response to carry, or the one pre-open refusal.
pub(super) enum StreamOpen {
    /// The inner request answered: its status is the audit row's status and its body is the
    /// frame source. Response headers have no carrying place in the frozen frame shape
    /// (ruling ②), so they are not forwarded - the S3 stop this slice registers.
    Opened {
        status: StatusCode,
        actor: String,
        body: Body,
    },
    /// The stream never opened: one unary refusal, and the actor only when the assertion
    /// verified before the refusal.
    Refused {
        reply: EntryReply,
        actor: Option<String>,
    },
}

/// `stream.request`: open one inner stream through [`stream_dispatch`], then carry its body to
/// `sink` as frames.
///
/// Exactly one `entry_route` row is written at open or at the pre-open refusal, never per
/// chunk (§1.4). The in-flight permit is held for the whole stream, so the shared device
/// `MAX_IN_FLIGHT=16` cap counts open streams, not only opening ones (ruling ④).
///
/// Frame discipline (ruling ②): `seq` starts at 0 and increases by one per frame; a chunk
/// carries `body_b64` and no code; a normal end sends exactly one `end`; an inner error or an
/// over-cap chunk sends exactly one `error` and nothing after it. A failed sink send stops the
/// stream at once and drops the inner body - no terminal retry storm, no draining the tail
/// (ruling I1, L519).
pub(super) async fn stream_request(
    router: Router,
    app: AppState,
    enabled: bool,
    _caller: String,
    call: EntryCall,
    sink: EntryStreamSink,
    in_flight: Arc<tokio::sync::Semaphore>,
) -> Option<EntryReply> {
    if !enabled {
        return Some(EntryReply::refused("entry_not_enabled"));
    }
    let entry_device = call
        .body
        .get("entry_device")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_owned();
    let request_id = call
        .body
        .get("request_id")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_owned();
    if let Err(error) = call.validate() {
        let code = match error {
            EntryCallError::UnsupportedVersion => "unsupported_version",
            EntryCallError::UnknownOp => "unknown_op",
            EntryCallError::Malformed => "malformed",
        };
        // A stream refused at the shape layer is still a dispatch refusal (ruling Q3): one row,
        // with no verified actor, exactly as the http arm's validate refusal writes it.
        audit_http_dispatch(&app, &entry_device, &request_id, 0, Some(code), None).await;
        return Some(EntryReply::refused(code));
    }
    let Ok(_permit) = in_flight.try_acquire_owned() else {
        // The shared cap: one unary refusal and zero stream frames (R-N2-8).
        audit_http_dispatch(
            &app,
            &entry_device,
            &request_id,
            0,
            Some("too_many_in_flight"),
            None,
        )
        .await;
        return Some(EntryReply::refused("too_many_in_flight"));
    };
    match stream_dispatch(&router, &app, &call.body).await {
        StreamOpen::Refused { reply, actor } => {
            let code = reply
                .body
                .get("error")
                .and_then(Value::as_str)
                .map(str::to_owned);
            audit_http_dispatch(
                &app,
                &entry_device,
                &request_id,
                0,
                code.as_deref(),
                actor.as_deref(),
            )
            .await;
            Some(reply)
        }
        StreamOpen::Opened {
            status,
            actor,
            body,
        } => {
            audit_http_dispatch(
                &app,
                &entry_device,
                &request_id,
                status.as_u16(),
                None,
                Some(&actor),
            )
            .await;
            let mut stream = body.into_data_stream();
            let mut seq: u64 = 0;
            while let Some(chunk) = stream.next().await {
                let frame = match chunk {
                    Ok(bytes) => EntryStreamFrame {
                        v: ENTRY_CALL_VERSION,
                        kind: StreamKind::Chunk,
                        seq,
                        body_b64: Some(base64_encode(&bytes)),
                        code: None,
                    },
                    Err(_) => EntryStreamFrame {
                        v: ENTRY_CALL_VERSION,
                        kind: StreamKind::Error,
                        seq,
                        body_b64: None,
                        code: Some("malformed".to_owned()),
                    },
                };
                if frame.kind == StreamKind::Error {
                    // One error terminal, then stop: returning drops the inner stream, and no
                    // end frame can follow.
                    let _ = sink(frame).await;
                    return None;
                }
                if frame.validate().is_err() {
                    // Over the per-chunk cap: refuse, never truncate (ruling ③). The prefix
                    // already sent is not rolled back; one error terminal takes this slot.
                    let _ = sink(EntryStreamFrame {
                        v: ENTRY_CALL_VERSION,
                        kind: StreamKind::Error,
                        seq,
                        body_b64: None,
                        code: Some("malformed".to_owned()),
                    })
                    .await;
                    return None;
                }
                if !sink(frame).await {
                    // The sink died (pump receiver dropped or socket closed): stop pulling and
                    // drop the inner body here - no retry, no drain (ruling I1).
                    return None;
                }
                seq += 1;
            }
            let _ = sink(EntryStreamFrame {
                v: ENTRY_CALL_VERSION,
                kind: StreamKind::End,
                seq,
                body_b64: None,
                code: None,
            })
            .await;
            None
        }
    }
}

/// The security half of `stream.request`: the same order as [`http_dispatch`] up to the inner
/// request, with the literal route table replaced by the L911 admission.
///
/// The assertion is re-verified here (one verification per open, U-C36-12), the encoded body
/// decodes, and the claimed route is admitted by mirroring http's non-empty shape - the stream
/// closed set is the downstream N3 handler's business, not a literal table in this door
/// (L911 exemption, R-N2-3). Credential headers are stripped exactly as http strips them, the
/// verified principal is the request's one extension identity, and the router answers.
async fn stream_dispatch(router: &Router, app: &AppState, body: &Value) -> StreamOpen {
    let text = |name: &str| body.get(name).and_then(Value::as_str);
    let (Some(method), Some(claimed_route), Some(path), Some(assertion)) = (
        text("method"),
        text("route"),
        text("path"),
        text("assertion"),
    ) else {
        // `validate` in the arm already closed this shape; unreachable in practice.
        return StreamOpen::Refused {
            reply: EntryReply::refused("malformed"),
            actor: None,
        };
    };
    let principal = match verify_assertion(app, assertion, (app.now)()) {
        Ok(principal) => principal,
        Err(code) => {
            return StreamOpen::Refused {
                reply: EntryReply::refused(code),
                actor: None,
            }
        }
    };
    let actor = principal.principal.as_hex();
    let request_bytes = match body.get("body_b64") {
        None | Some(Value::Null) => Vec::new(),
        Some(Value::String(text)) if text.is_empty() => Vec::new(),
        Some(Value::String(text)) => match crate::captures::decode_base64(text) {
            Some(bytes) => bytes,
            None => {
                return StreamOpen::Refused {
                    reply: EntryReply::refused("malformed"),
                    actor: Some(actor),
                }
            }
        },
        Some(_) => {
            return StreamOpen::Refused {
                reply: EntryReply::refused("malformed"),
                actor: Some(actor),
            }
        }
    };
    // L911: admission mirrors http's non-empty route shape, not its literal table. `validate`
    // already refuses an empty claimed route; this guard keeps the mirror explicit.
    if claimed_route.is_empty() {
        return StreamOpen::Refused {
            reply: EntryReply::refused("route_mismatch"),
            actor: Some(actor),
        };
    }
    // `/ops/frames` is WebSocket-only: the router answers a plain GET with 501, so the stream
    // half reads the same frame hub a viewer socket reads. The target is the request's
    // `?target=` query - the key the channel registration already carries - resolved through
    // the registry's own fixed-target rule. A request the WS door would serve list-only, or
    // refuse, keeps the route's ordinary answer (the branch falls through).
    if claimed_route == "ops.frames" && method == "GET" && path == "/ops/frames" {
        if let Some(opened) = frames_stream(app, body, &actor).await {
            return opened;
        }
    }
    let method = Method::from_bytes(method.as_bytes()).unwrap_or(Method::GET);
    let uri = match body.get("query").and_then(Value::as_str) {
        Some(query) if !query.is_empty() => format!("{path}?{query}"),
        _ => path.to_owned(),
    };
    let mut builder = Request::builder().method(method).uri(uri);
    if let Some(headers) = body.get("headers").and_then(Value::as_object) {
        for (name, value) in headers {
            if !http_header_forwarded(name) {
                continue;
            }
            let Some(value) = value.as_str() else {
                continue;
            };
            if let (Ok(name), Ok(value)) = (
                HeaderName::from_bytes(name.as_bytes()),
                HeaderValue::from_str(value),
            ) {
                builder = builder.header(name, value);
            }
        }
    }
    let mut request = match builder.body(Body::from(request_bytes)) {
        Ok(request) => request,
        Err(_) => {
            return StreamOpen::Refused {
                reply: EntryReply::refused("malformed"),
                actor: Some(actor),
            }
        }
    };
    request.extensions_mut().insert(principal);
    let response = match router.clone().oneshot(request).await {
        Ok(response) => response,
        Err(infallible) => match infallible {},
    };
    StreamOpen::Opened {
        status: response.status(),
        actor,
        body: response.into_body(),
    }
}

/// The `/ops/frames` stream half: subscribe to the named target's frame hub and carry its
/// broadcast messages as stream chunks.
///
/// `None` means no hub applies (the request names no target and no fixed target is configured),
/// so the caller falls through to the route's ordinary answer. A subscription the registry
/// refuses is the one unary refusal; an opened one is a body that ends after E6.
pub(super) async fn frames_stream(app: &AppState, body: &Value, actor: &str) -> Option<StreamOpen> {
    let requested = body.get("query").and_then(Value::as_str).and_then(|query| {
        query.split('&').find_map(|pair| {
            let (name, value) = pair.split_once('=')?;
            (name == "target" && !value.is_empty()).then(|| value.to_owned())
        })
    });
    match app
        .ops_frames_registry()
        .entry_subscription(app, requested.as_deref())?
    {
        Ok(subscription) => Some(StreamOpen::Opened {
            status: StatusCode::OK,
            actor: actor.to_owned(),
            body: Body::from_stream(subscription.into_stream()),
        }),
        Err(code) => Some(StreamOpen::Refused {
            reply: EntryReply::refused(code),
            actor: Some(actor.to_owned()),
        }),
    }
}

/// The `cursor` a validated stream request carries (a payload byte offset), if any.
///
/// The protocol layer already judged its type (`u64`) and the closed field set; this read only
/// registers the value for the N3 registry - mapping it onto an inner `?from=` is N8's slice,
/// never this one's (U-C36-5).
pub(crate) fn stream_cursor(body: &Value) -> Option<u64> {
    body.get("cursor").and_then(Value::as_u64)
}

/// What one upstream stream frame did at the receive arm.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum StreamUpOutcome {
    /// A registered `{keyframe: true}` was forwarded to its feed exactly once.
    Forwarded,
    /// Unknown kind, wrong shape, bad version, no owning stream, or a registered feed that is
    /// gone: nothing forwarded.
    Ignored,
    /// `{pause}`/`{target}` on a registered stream: known and recorded, but no hub state is
    /// invented before ruling ⑥ refines their semantics (C2 half-gate).
    RegisteredNoForward,
}

/// Receive one upstream stream frame: judge its kind and forward at most once.
///
/// `key` is the registered feed of the stream the frame's id named, or `None` when the id owns
/// no stream. The body is a one-member object from the closed set: `{keyframe: true}` asks the
/// feed once; `{pause: bool}` and `{target: "..."}` are known kinds with zero forwarding until
/// ruling ⑥ defines their hub landing; anything else forwards nothing.
pub(crate) fn stream_up_receive(
    key: Option<&FeedKey>,
    up: &EntryStreamUp,
    forward: &dyn Fn(&FeedKey) -> bool,
) -> StreamUpOutcome {
    if up.v != ENTRY_CALL_VERSION || up.validate().is_err() {
        return StreamUpOutcome::Ignored;
    }
    let Some(key) = key else {
        return StreamUpOutcome::Ignored;
    };
    let Some(body) = up.body.as_object() else {
        return StreamUpOutcome::Ignored;
    };
    if body.len() != 1 {
        return StreamUpOutcome::Ignored;
    }
    if body.get("keyframe").and_then(Value::as_bool) == Some(true) {
        // The feed's own answer is the outcome: a registered target whose feed is gone
        // forwarded nothing, and claiming `Forwarded` would hide that.
        return if forward(key) {
            StreamUpOutcome::Forwarded
        } else {
            StreamUpOutcome::Ignored
        };
    }
    if body.get("pause").is_some_and(Value::is_boolean) {
        return StreamUpOutcome::RegisteredNoForward;
    }
    if body.get("target").is_some_and(Value::is_string) {
        return StreamUpOutcome::RegisteredNoForward;
    }
    StreamUpOutcome::Ignored
}
