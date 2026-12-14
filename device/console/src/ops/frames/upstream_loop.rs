//! Target addressing and the upstream device feed loop: which targets may be named and
//! how their URLs are built, plus the dial/publish/retry loop that carries one device's
//! frames into its hub. Extracted from `frames.rs`; the registry that owns the feeds this
//! loop publishes into lives in `hub`, the viewer socket and route handler stay behind.

use std::sync::atomic::Ordering;
use std::sync::{Arc, Weak};

use axum::http::StatusCode;
use futures_util::{SinkExt, StreamExt};
use serde_json::{json, Value};
use tokio::sync::mpsc;
use tokio_tungstenite::connect_async;
use tokio_tungstenite::tungstenite::client::IntoClientRequest;
use tokio_tungstenite::tungstenite::Message as UpstreamMessage;

use super::{
    bounded_upstream, classify, malformed_gap, normalize, Credential, Feed, FeedConfig, FeedError,
    FeedRegistry, FrameRejection, UpstreamControl, WireKind, CONSOLE_GRANT_HEADER,
    DEVICE_TOKEN_HEADER, PROTOCOL,
};

/// Retry backoff for a dropped device stream: 1, 2, 4, 8, 16, 30 s, then 30 s.
const RETRY_DELAYS_MS: [u64; 6] = [1_000, 2_000, 4_000, 8_000, 16_000, 30_000];

/// Why a requested target was refused before any device work.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum TargetRefusal {
    /// Not `^[A-Za-z0-9._-]{1,128}$`.
    Invalid,
    /// The configured upstream names one target and this is a different one.
    Fixed,
}

/// Why a viewer could not take a subscription.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum SubscribeError {
    Target(TargetRefusal),
    Config(FeedError),
    FeedLimit,
    ViewerLimit,
}

impl SubscribeError {
    /// The WS error code this refusal is sent as.
    pub(crate) fn code(self) -> &'static str {
        match self {
            Self::Target(TargetRefusal::Invalid) => "target_invalid",
            Self::Target(TargetRefusal::Fixed) => "target_fixed",
            Self::Config(error) => error.code(),
            Self::FeedLimit => "feed_limit",
            Self::ViewerLimit => "viewer_limit",
        }
    }
}

/// The target alphabet: it excludes every URI delimiter (`/ ? # & = @ :` and space), so a target
/// can only ever be one query value appended to the configured base.
pub(crate) fn valid_target(target: &str) -> bool {
    !target.is_empty()
        && target.len() <= 128
        && target
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'_' | b'-'))
}

/// The device URL for one target: the configured base is kept verbatim (scheme, authority, path and
/// every other query pair); only a `target` pair is replaced. A target never contributes a host or
/// a path.
pub(crate) fn target_url(base: &str, target: &str) -> Result<String, TargetRefusal> {
    if !valid_target(target) {
        return Err(TargetRefusal::Invalid);
    }
    let uri: axum::http::Uri = base.parse().map_err(|_| TargetRefusal::Invalid)?;
    let (scheme, authority) = match (uri.scheme(), uri.authority()) {
        (Some(scheme), Some(authority)) => (scheme.clone(), authority.clone()),
        _ => return Err(TargetRefusal::Invalid),
    };
    let mut query: Vec<String> = uri
        .query()
        .unwrap_or_default()
        .split('&')
        .filter(|pair| !pair.is_empty())
        .filter(|pair| pair.split('=').next() != Some("target"))
        .map(str::to_owned)
        .collect();
    query.push(format!("target={target}"));
    let path_and_query: axum::http::uri::PathAndQuery =
        format!("{}?{}", uri.path(), query.join("&"))
            .parse()
            .map_err(|_| TargetRefusal::Invalid)?;
    axum::http::Uri::builder()
        .scheme(scheme)
        .authority(authority)
        .path_and_query(path_and_query)
        .build()
        .map(|uri| uri.to_string())
        .map_err(|_| TargetRefusal::Invalid)
}

/// The device HTTP origin for the target list: the configured upstream's scheme (`ws` -> `http`,
/// `wss` -> `https`) and authority, with the panel route's fixed path. Nothing from a request
/// contributes to it, and the upstream's own path and query are dropped: the list is not the
/// frames route.
pub(crate) fn http_base(upstream: &str) -> Option<axum::http::Uri> {
    let uri: axum::http::Uri = upstream.parse().ok()?;
    let scheme = match uri.scheme_str()? {
        "ws" => "http",
        "wss" => "https",
        _ => return None,
    };
    let authority = uri.authority()?.clone();
    axum::http::Uri::builder()
        .scheme(scheme)
        .authority(authority)
        .path_and_query("/api/panel/browser")
        .build()
        .ok()
}

/// How one device-feed attempt ended.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum FeedSignal {
    /// The stream ended. `connected` says the handshake succeeded during this attempt, which is
    /// what resets the backoff and starts a new outage.
    Closed { connected: bool },
    /// E6: the device has no managed pack. Forwarded once, never retried.
    Terminal,
}

/// Retry backoff after a dropped device stream: 1, 2, 4, 8, 16, 30 s and then 30 s.
fn retry_delay(attempt: u32) -> std::time::Duration {
    let index = (attempt as usize).min(RETRY_DELAYS_MS.len() - 1);
    std::time::Duration::from_millis(RETRY_DELAYS_MS[index])
}

/// One target's device feed task: dial, publish, and on a dropped stream publish one explicit gap
/// per outage and retry with a capped backoff, so viewers get a gap rather than silence. E6 is
/// terminal. It ends when the last viewer's drop aborts it.
pub(crate) fn spawn_device_feed(
    feed: Arc<Feed>,
    config: FeedConfig,
    mut control: mpsc::Receiver<UpstreamControl>,
    registry: Weak<FeedRegistry>,
) -> tokio::task::JoinHandle<()> {
    tokio::spawn(async move {
        let mut attempt = 0u32;
        let mut reported = false;
        loop {
            // The same receiver is reused across retries, so a queued keyframe survives a
            // reconnect instead of dying with the old socket.
            let detail = match device_feed(&config, &feed, &mut control).await {
                Ok(FeedSignal::Terminal) => {
                    // The E6 was published before this return, and the entry must not outlive the
                    // task: retire it now, while old viewers finish closing on their own.
                    if let Some(registry) = registry.upgrade() {
                        registry.retire(&feed);
                    }
                    return;
                }
                Ok(FeedSignal::Closed { connected }) => {
                    if connected {
                        attempt = 0;
                        reported = false;
                    }
                    "upstream_unreachable"
                }
                Err(error) => error.code(),
            };
            // One gap per outage: the first failure, or the first after a live connection. A
            // retry inside the same outage stays silent.
            if !reported {
                feed.publish(json!({
                    "gap": { "reason": "relay_rejected", "detail": detail }
                }));
                reported = true;
            }
            tokio::time::sleep(retry_delay(attempt)).await;
            attempt = attempt.saturating_add(1);
        }
    })
}

/// Dial the device frame stream and publish every valid v1 message to `hub`. Bounded by the hub's
/// byte-sized channel; a slow viewer gets `relay_lag` rather than stalling this loop (backend §6).
pub(crate) async fn device_feed(
    config: &FeedConfig,
    feed: &Feed,
    control: &mut mpsc::Receiver<UpstreamControl>,
) -> Result<FeedSignal, FeedError> {
    let publish = |message: Value| feed.publish(message);
    // `into_client_request` mints the Sec-WebSocket-Key/Version a bare `Request::builder` would
    // omit; the device's axum upgrade rejects a client that leaves them out.
    let mut request = config
        .url
        .as_str()
        .into_client_request()
        .map_err(|_| FeedError::Handshake)?;
    request
        .headers_mut()
        .insert("sec-websocket-protocol", PROTOCOL.parse().unwrap());
    match &config.credential {
        Credential::PanelToken(token) => {
            request.headers_mut().insert(
                DEVICE_TOKEN_HEADER,
                token.parse().map_err(|_| FeedError::Handshake)?,
            );
            // The device's `/ops/frames` uses the same loopback panel-token gate as its other reads;
            // the console's capability token is that boot's panel token, never a new store (§5).
            request.headers_mut().insert(
                "x-summrise-panel",
                token.parse().map_err(|_| FeedError::Handshake)?,
            );
        }
        Credential::ConsoleGrant(signer) => {
            // One fresh envelope per attempt: the device admits a nonce once, so a reconnect must
            // sign again rather than replay the envelope that just closed.
            let envelope = signer.fresh().map_err(|_| FeedError::Signing)?;
            let text = serde_json::to_string(&envelope).map_err(|_| FeedError::Signing)?;
            request.headers_mut().insert(
                CONSOLE_GRANT_HEADER,
                text.parse().map_err(|_| FeedError::Signing)?,
            );
        }
    }
    let (socket, _) = connect_async(request).await.map_err(|error| match error {
        // A 403 is the device saying "this credential is not acceptable": report it as a
        // credential failure, not as an unreachable upstream.
        tokio_tungstenite::tungstenite::Error::Http(response)
            if response.status().as_u16() == StatusCode::FORBIDDEN.as_u16() =>
        {
            FeedError::Refused
        }
        _ => FeedError::Handshake,
    })?;
    let (mut sink, mut stream) = socket.split();
    loop {
        tokio::select! {
            message = stream.next() => {
                let Some(message) = message else { break };
                let text = match message {
                    Ok(UpstreamMessage::Text(text)) => text,
                    Ok(_) => continue,
                    Err(_) => break,
                };
                let value = match bounded_upstream(text.as_str()) {
                    Ok(value) => value,
                    Err(rejection) => {
                        publish(malformed_gap(&rejection));
                        continue;
                    }
                };
                match classify(&value) {
                    // A control echo is not a frame. Dropping it here is the malformed-gap fix.
                    WireKind::Control => continue,
                    WireKind::Gap => {
                        publish(value);
                    }
                    WireKind::EmptyState => {
                        // E6 is terminal: mark it BEFORE publishing, so a viewer that subscribes
                        // concurrently either receives this E6 or is rebound to a fresh feed -
                        // never joins this one after the only message it will ever send.
                        feed.terminal.store(true, Ordering::SeqCst);
                        publish(value);
                        return Ok(FeedSignal::Terminal);
                    }
                    WireKind::Frame => match normalize(&value) {
                        Ok(frame) => {
                            publish(frame);
                        }
                        Err(rejection) => {
                            publish(malformed_gap(&rejection));
                        }
                    },
                    WireKind::Malformed(key) => {
                        publish(malformed_gap(&FrameRejection::Malformed(key)));
                    }
                }

            }
            // A queued viewer request goes out on the same socket. A failed write ends this
            // attempt, so the retry loop publishes `upstream_unreachable` like any dropped stream.
            request = control.recv() => {
                let Some(request) = request else { break };
                if sink.send(request.message()).await.is_err() {
                    return Err(FeedError::Handshake);
                }
            }
        }
    }
    Ok(FeedSignal::Closed { connected: true })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn target_url_is_built_from_the_configured_base_only() {
        let base = "ws://127.0.0.1:7738/ops/frames?mode=live&target=old&x=1";
        assert_eq!(
            target_url(base, "cdp-1").expect("a valid target"),
            "ws://127.0.0.1:7738/ops/frames?mode=live&x=1&target=cdp-1"
        );
        // No query on the base: the path is kept and exactly one pair is added.
        assert_eq!(
            target_url("ws://127.0.0.1:7738/ops/frames", "cdp-1").unwrap(),
            "ws://127.0.0.1:7738/ops/frames?target=cdp-1"
        );
        // The target is a query value only: it can never move the host or the path.
        assert_eq!(
            target_url("ws://127.0.0.1:7738/ops/frames", "evil.example").unwrap(),
            "ws://127.0.0.1:7738/ops/frames?target=evil.example"
        );
        // A base that is not an absolute URI is refused, never guessed.
        assert_eq!(
            target_url("/ops/frames", "cdp-1"),
            Err(TargetRefusal::Invalid)
        );
    }

    #[test]
    fn invalid_targets_are_refused() {
        for bad in ["", "a/b", "a?b", "a#b", "a@b", "ws://x", "a b"] {
            assert!(!valid_target(bad), "{bad:?}");
            assert_eq!(
                target_url("ws://127.0.0.1:7738/ops/frames", bad),
                Err(TargetRefusal::Invalid),
                "{bad:?}"
            );
        }
        let long = "a".repeat(129);
        assert!(!valid_target(&long));
        assert_eq!(
            target_url("ws://127.0.0.1:7738/ops/frames", &long),
            Err(TargetRefusal::Invalid)
        );
        for good in ["cdp-1", "A_z.9"] {
            assert!(valid_target(good), "{good:?}");
        }
        assert!(valid_target(&"a".repeat(128)));
    }

    #[test]
    fn retry_delay_grows_and_caps() {
        let seconds: Vec<u64> = (0..8)
            .map(|attempt| retry_delay(attempt).as_secs())
            .collect();
        assert_eq!(seconds, vec![1, 2, 4, 8, 16, 30, 30, 30]);
    }

    #[test]
    fn http_base_is_derived_from_the_configured_upstream_only() {
        assert_eq!(
            http_base("ws://127.0.0.1:7738/ops/frames?target=cdp-1")
                .unwrap()
                .to_string(),
            "http://127.0.0.1:7738/api/panel/browser"
        );
        assert_eq!(
            http_base("wss://device.test/ops/frames")
                .unwrap()
                .to_string(),
            "https://device.test/api/panel/browser"
        );
        assert_eq!(http_base("http://127.0.0.1:1/ops/frames"), None);
        assert_eq!(http_base("not a url"), None);
    }
}
