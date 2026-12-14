//! The Ops workspace's HTTP doors: the frame seam and the frames websocket.
//!
//! [`ops_frame`] answers one frame and [`ops_frames_ws`] upgrades to the frames stream; both are
//! gated exactly like the other device-local reads. The router in [`crate::http`] mounts them,
//! and the stream projection itself lives in [`crate::browse::ops_frames`].

use super::*;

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
    // The closed empty-state vocabulary's E6 pair. The vocabulary retires with the legacy
    // activity page (panel-retirement S4), so this route names the one entry it answers.
    let (code, label) = ("E6", "no-managed-chrome");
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
