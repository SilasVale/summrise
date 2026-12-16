//! The stream half of the entry door (C3-4/N2): opening one inner stream and carrying it.
//!
//! `stream_request` opens one stream through `stream_dispatch`, writes the one `entry_route`
//! row, and turns the inner body into bounded `entry.stream.v1` frames; `stream_up_receive` is
//! the upstream arm that judges one frame and forwards at most once. The body/header helpers and
//! the `entry_route` audit row live in [`super::audit`].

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

use super::audit::{audit_http_dispatch, base64_encode, http_header_forwarded};
use super::{verify_assertion, EntryStreamSink, FeedKey};

/// Standard, padded base64, decoded for the entry's `body_b64` carrier.
///
/// The console needs exactly one direction and one alphabet here (the entry's stream-open body),
/// so the dozen lines live beside their one caller instead of a new dependency.
fn decode_base64(text: &str) -> Option<Vec<u8>> {
    let bytes = text.as_bytes();
    if bytes.is_empty() || !bytes.len().is_multiple_of(4) {
        return None;
    }
    let chunks = bytes.len() / 4;
    let mut out = Vec::with_capacity(chunks * 3);
    for (index, chunk) in bytes.as_chunks::<4>().0.iter().enumerate() {
        let last = index + 1 == chunks;
        let mut values = [0u8; 4];
        let mut padding = 0usize;
        for (slot, byte) in chunk.iter().copied().enumerate() {
            values[slot] = match byte {
                b'A'..=b'Z' => byte - b'A',
                b'a'..=b'z' => byte - b'a' + 26,
                b'0'..=b'9' => byte - b'0' + 52,
                b'+' => 62,
                b'/' => 63,
                b'=' => {
                    padding += 1;
                    0
                }
                _ => return None,
            };
        }
        // At most two characters are padding, and only the final chunk may carry any: `=AAA` and
        // `AA=A` are not base64, and neither is a `=` in the middle of a long body.
        if padding > 2 || (padding > 0 && !last) || chunk[..4 - padding].contains(&b'=') {
            return None;
        }
        out.push((values[0] << 2) | (values[1] >> 4));
        if padding < 2 {
            out.push((values[1] << 4) | (values[2] >> 2));
        }
        if padding < 1 {
            out.push((values[2] << 6) | values[3]);
        }
    }
    Some(out)
}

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
        Some(Value::String(text)) => match decode_base64(text) {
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
