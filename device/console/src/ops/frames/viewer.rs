//! The viewer socket half of the frame relay: one upgraded WebSocket per operator
//! viewer, carrying the hello, the relayed frames and the client control messages that
//! pause, request a keyframe or switch target. Extracted from `frames.rs`; the hub it
//! subscribes to lives in `hub`, the wire decisions in `wire`, and the route handler and
//! its tests stay behind.

use std::sync::Arc;
use std::time::Instant;

use axum::extract::ws::{close_code, CloseFrame, Message};
use serde_json::{json, Value};
use tokio::sync::broadcast;

use super::super::Viewer;
use super::{
    authorize_control, malformed_gap, parse_control, relay_message, Control, FeedRegistry,
    FeedSubscription, FrameParams, GrantSigning, SubscribeError, TargetRefusal, FEED_QUEUE_SLOTS,
    FRAMES_PATH, PROTOCOL, SWITCH_MIN_INTERVAL,
};

/// Per-viewer socket loop. Split out of the handler so the whole device-feed → hub → WS-client path
/// is unit-testable without constructing the console's full `AppState`.
pub(crate) async fn serve_viewer_socket(
    mut socket: axum::extract::ws::WebSocket,
    viewer: Viewer,
    params: FrameParams,
    registry: Arc<FeedRegistry>,
    signing: GrantSigning,
) {
    // Revalidate: the handler already refused an invalid target before the upgrade, but a direct
    // caller gets the same explicit refusal instead of a silent close.
    let requested = match registry.validate_request(params.target.as_deref()) {
        Ok(target) => target,
        Err(refusal) => {
            let code = match refusal {
                TargetRefusal::Invalid => "target_invalid",
                TargetRefusal::Fixed => "target_fixed",
            };
            let _ = socket
                .send(Message::Text(json!({ "error": code }).to_string()))
                .await;
            return;
        }
    };
    let mut subscription = match requested {
        None => None,
        Some(target) => {
            // A viewer-chosen target must be on the device's machine-scope list before any feed
            // dials it: the console is the enforcement point, because the device's cast route
            // checks no ownership. A fixed upstream is exempt (configuration, not a choice).
            if let Err(refusal) = registry.bind_allowed(&target).await {
                let _ = socket
                    .send(Message::Text(
                        json!({ "error": refusal.code() }).to_string(),
                    ))
                    .await;
                return;
            }
            match registry.subscribe(&target, &signing) {
                Ok(subscription) => Some(subscription),
                Err(error) => {
                    if matches!(
                        error,
                        SubscribeError::FeedLimit | SubscribeError::ViewerLimit
                    ) {
                        // A limit is a policy close, not a retryable upstream failure.
                        let _ = socket
                            .send(Message::Text(json!({ "error": error.code() }).to_string()))
                            .await;
                        let frame = CloseFrame {
                            code: close_code::POLICY,
                            reason: error.code().into(),
                        };
                        let _ = socket.send(Message::Close(Some(frame))).await;
                    } else {
                        let gap = json!({
                            "gap": { "reason": "relay_rejected", "detail": error.code() }
                        });
                        let _ = socket.send(Message::Text(gap.to_string())).await;
                    }
                    return;
                }
            }
        }
    };
    let viewer_id = viewer.id.clone();
    let mut bound_target = subscription.as_ref().map(|s| s.feed().target().to_owned());
    let mut generation = subscription.as_ref().map(FeedSubscription::generation);
    let mut feed = subscription.as_ref().map(|s| s.feed().clone());
    let hello = json!({
        "hello": {
            "route": FRAMES_PATH,
            "viewer": viewer_id,
            "redacted": viewer.redacted(),
            "queued": FEED_QUEUE_SLOTS,
            "target": bound_target,
            "gen": generation,
            "protocol": PROTOCOL,
        }
    });
    if socket.send(Message::Text(hello.to_string())).await.is_err() {
        return;
    }
    let mut paused = false;
    // Per connection, not per feed: the device cast a switch may start belongs to this viewer.
    let mut last_switch: Option<Instant> = None;
    loop {
        tokio::select! {
            next = recv_next(&mut subscription) => match next {
                Ok(value) => {
                    if value.get("empty_state").is_some() {
                        if socket.send(Message::Text(value.to_string())).await.is_err() {
                            break;
                        }
                        break; // E6: hand the UI the empty state, then close cleanly.
                    }
                    if paused {
                        continue;
                    }
                    match relay_message(&viewer, &value) {
                        Ok(Some(frame)) => {
                            if socket.send(Message::Text(frame.to_string())).await.is_err() {
                                break;
                            }
                        }
                        Ok(None) => {} // a control echo is not a frame: neither relay nor gap.
                        Err(rejection) => {
                            if socket
                                .send(Message::Text(malformed_gap(&rejection).to_string()))
                                .await
                                .is_err()
                            {
                                break;
                            }
                        }
                    }
                }
                Err(broadcast::error::RecvError::Lagged(count)) => {
                    let gap = json!({
                        "gap": { "count": count, "reason": "relay_lag" }
                    });
                    if socket.send(Message::Text(gap.to_string())).await.is_err() {
                        break;
                    }
                }
                Err(broadcast::error::RecvError::Closed) => break,
            },
            client = socket.recv() => match client {
                Some(Ok(Message::Text(text))) => {
                    let value = serde_json::from_str::<Value>(text.as_str()).unwrap_or(Value::Null);
                    let Some(control) = parse_control(&value) else { continue };
                    // Duplex actions are checked again at use time, not only at subscribe (§5).
                    if let Err(refusal) = authorize_control(&viewer, &control) {
                        let refusal = json!({
                            "error": refusal.code(),
                            "required": Viewer::TAKEOVER,
                        });
                        if socket.send(Message::Text(refusal.to_string())).await.is_err() {
                            break;
                        }
                        continue;
                    }
                    // The ack reports what actually happened: a keyframe is only applied if the
                    // feed queued it (never a hub publish - that made the relay read its own ack
                    // as a malformed device frame), and a target moves only when the connection
                    // really rebinds.
                    let ack = match control {
                        Control::Pause(value) => {
                            paused = value;
                            json!({ "control": "pause", "applied": true })
                        }
                        Control::ListTargets => match registry.list_targets().await {
                            Ok(targets) => {
                                let available: Vec<Value> = targets
                                    .iter()
                                    .map(|target| target.to_json(viewer.redacted()))
                                    .collect();
                                json!({
                                    "targets": {
                                        "available": available,
                                        "current": bound_target,
                                    }
                                })
                            }
                            Err(error) => json!({ "targets": { "error": error.code() } }),
                        },
                        Control::Keyframe => match &feed {
                            Some(feed) => json!({
                                "control": "keyframe",
                                "applied": feed.request_keyframe(),
                            }),
                            None => json!({
                                "control": "keyframe",
                                "applied": false,
                                "reason": "unbound",
                            }),
                        },
                        Control::Target(target) => {
                            // In-band switch: the connection's binding moves; the old feed stays
                            // for its other viewers. Takeover was checked above. A viewer-chosen
                            // target must be on the device's list before it dials; a fixed
                            // upstream is configuration, not a choice.
                            if target.is_empty() {
                                json!({
                                    "control": "target",
                                    "applied": false,
                                    "reason": "target_invalid",
                                })
                            } else if bound_target.as_deref() == Some(target.as_str()) {
                                json!({
                                    "control": "target",
                                    "applied": true,
                                    "target": target,
                                    "gen": generation,
                                })
                            } else if registry.settings().target().is_some() {
                                json!({
                                    "control": "target",
                                    "applied": false,
                                    "reason": "target_fixed",
                                })
                            } else if last_switch
                                .is_some_and(|at| at.elapsed() < SWITCH_MIN_INTERVAL)
                            {
                                let mut ack = json!({
                                    "control": "target",
                                    "applied": false,
                                    "reason": "target_switch_rate_limited",
                                    "next": crate::mcp::next_step(
                                        "wait_and_retry",
                                        "a target switch may start a new cast on the device; wait a second and send the same switch again",
                                    ),
                                });
                                ack["next"]["retry_after_ms"] =
                                    json!(SWITCH_MIN_INTERVAL.as_millis() as u64);
                                ack
                            } else {
                                match registry.bind_allowed(&target).await {
                                    Err(refusal) => json!({
                                        "control": "target",
                                        "applied": false,
                                        "reason": refusal.code(),
                                    }),
                                    Ok(()) => match registry.subscribe(&target, &signing) {
                                        Ok(next) => {
                                            let next_gen = next.generation();
                                            // Replace in this same iteration: recv_next reads the
                                            // new receiver from the next one, so no frame of the
                                            // old target can arrive after this ack.
                                            drop(subscription.replace(next));
                                            feed = subscription
                                                .as_ref()
                                                .map(|subscription| subscription.feed().clone());
                                            bound_target = Some(target.clone());
                                            generation = Some(next_gen);
                                            last_switch = Some(Instant::now());
                                            json!({
                                                "control": "target",
                                                "applied": true,
                                                "target": target,
                                                "gen": next_gen,
                                            })
                                        }
                                        Err(error) => json!({
                                            "control": "target",
                                            "applied": false,
                                            "reason": error.code(),
                                        }),
                                    },
                                }
                            }
                        }
                    };
                    if socket.send(Message::Text(ack.to_string())).await.is_err() {
                        break;
                    }
                }
                Some(Ok(Message::Close(_))) | None => break,
                Some(Ok(Message::Ping(_))) | Some(Ok(Message::Pong(_)))
                | Some(Ok(Message::Binary(_))) => {}
                Some(Err(_)) => break,
            },
        }
    }
}

/// The next frame for a bound viewer. An unbound (list-only) socket has no feed, so this never
/// resolves and the select stays on the client arm.
async fn recv_next(
    subscription: &mut Option<FeedSubscription>,
) -> Result<Value, broadcast::error::RecvError> {
    match subscription {
        Some(subscription) => subscription.receiver.recv().await,
        None => std::future::pending().await,
    }
}
