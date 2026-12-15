//! The transport-failure mapping: a channel failure's status, its sentence and its audit detail.
//!
//! Split from `http.rs` as the contiguous block from `TransportFailure` to its `into_response`:
//! what the console can prove about a device it could not reach ([`LinkState`], [`LinkRefusal`]),
//! the one sentence both doors render for a silence, and the mapping onto the proxy's status
//! contract. `http.rs` keeps the generic helpers (`lock`, the clock).

use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};

use super::{lock, ApiError, Inner, BUSY_RETRY_AFTER_MS, RETRY_AFTER_MS};
use crate::channels::RequestError;

/// How a transport failure is answered, and whether the operator may retry.
pub(super) struct TransportFailure {
    pub(super) error: ApiError,
    /// The audit detail: the same fact the wire error names.
    pub(super) detail: &'static str,
}

/// What the console can prove about a device it could not reach, from the device's last frame.
///
/// This is the ONE derivation both the operator's tool read and the MCP door use, so the two
/// never tell different stories about the same silence.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum LinkState {
    /// The device was heard inside [`crate::channels::PRESENCE_WINDOW`]: its channel is between
    /// connections, and the next reconnect attempt is still recent. Nothing is known to be lost.
    Reconnecting,
    /// The last frame (or, after a console restart, the last accepted channel) is older than that
    /// window. The silence is the fact, and an age can be stated. `None` is a device the console
    /// has never heard: there is no moment to age.
    NotConnected { since_ms: Option<u64> },
}

/// How long after its last frame the console still calls a missing device "reconnecting".
///
/// It is the presence window itself: that is the moment the fleet stops counting the device as
/// online, so it is also the longest the console can say "it was just here" without inventing a
/// recovery it cannot observe. Past it, the sentence is the age of the silence.
const RECONNECT_GRACE_MS: u64 = crate::channels::PRESENCE_WINDOW.as_millis() as u64;

impl Inner {
    /// What the console can say about this device's link now, from its last frame.
    ///
    /// The frame is the evidence. A console restarted mid-outage has none, so the registry's last
    /// accepted channel is the fallback: the device's first frame arrives on the channel it opened,
    /// and the open is a known moment. A device the console has never seen has no moment; it reads
    /// as not connected since the console started rather than inventing a frame time.
    pub(super) fn link_state(&self, device_id: &str, now_ms: u64) -> LinkState {
        let since_ms = self.channels.last_frame(device_id).or_else(|| {
            lock(&self.devices)
                .get(device_id)
                .map(|device| device.last_seen_ms)
        });
        match since_ms {
            Some(since_ms) if now_ms.saturating_sub(since_ms) <= RECONNECT_GRACE_MS => {
                LinkState::Reconnecting
            }
            since_ms => LinkState::NotConnected { since_ms },
        }
    }
}

/// One refusal for a missing device, as both doors render it.
pub(super) struct LinkRefusal {
    pub(super) error: &'static str,
    pub(super) message: String,
    pub(super) retry_after_ms: Option<u64>,
    /// The audit detail: the same fact the wire error names.
    pub(super) detail: &'static str,
}

impl LinkRefusal {
    pub(super) fn from_state(state: LinkState, now_ms: u64) -> Self {
        match state {
            LinkState::Reconnecting => LinkRefusal {
                error: "device reconnecting",
                message: "this machine is reconnecting; try again in a moment".to_owned(),
                retry_after_ms: Some(RETRY_AFTER_MS),
                detail: "device reconnecting",
            },
            LinkState::NotConnected { since_ms: None } => LinkRefusal {
                error: "device not connected",
                message: "this machine is not connected; the console has not heard from it since \
                          it started. Connect it, then try again"
                    .to_owned(),
                retry_after_ms: None,
                detail: "device not connected",
            },
            LinkState::NotConnected {
                since_ms: Some(since_ms),
            } => LinkRefusal {
                error: "device not connected",
                message: format!(
                    "this machine is not connected since {} ago; connect it, then try again",
                    age_sentence(now_ms.saturating_sub(since_ms))
                ),
                retry_after_ms: None,
                detail: "device not connected",
            },
        }
    }

    pub(super) fn into_api_error(self) -> ApiError {
        let error = ApiError::unavailable(self.error).saying(self.message);
        match self.retry_after_ms {
            Some(retry_after_ms) => error.retrying(retry_after_ms),
            None => error,
        }
    }
}

/// A silence in the fleet's own units: seconds, minutes, then hours and minutes, then days.
///
/// The page's `seenAgo` uses the same units; a console sentence and the row above it must not
/// disagree about how long five hours is.
pub(super) fn age_sentence(elapsed_ms: u64) -> String {
    let seconds = (elapsed_ms + 500) / 1_000;
    if seconds < 60 {
        return format!("{seconds}s");
    }
    let minutes = (elapsed_ms + 30_000) / 60_000;
    if minutes < 60 {
        return format!("{minutes}m");
    }
    let hours = minutes / 60;
    let rest = minutes % 60;
    if hours < 24 {
        return if rest == 0 {
            format!("{hours}h")
        } else {
            format!("{hours}h {rest:02}m")
        };
    }
    let days = hours / 24;
    let rest = hours % 24;
    if rest == 0 {
        format!("{days}d")
    } else {
        format!("{days}d {rest}h")
    }
}

/// Map the channel's failure onto the proxy's status contract.
///
/// `503` is reserved for "nothing was written": a device between channels, or a full queue. A
/// disconnect after send is `502`; a send or reply timeout is `504`. These unknown outcomes carry
/// no retry hint, because the device may have executed the request.
///
/// `link` is read only for [`RequestError::Offline`]; every other failure has its own state.
pub(super) fn failure_for(error: RequestError, link: LinkState, now_ms: u64) -> TransportFailure {
    let (error, detail) = match error {
        RequestError::Offline => {
            let refusal = LinkRefusal::from_state(link, now_ms);
            let detail = refusal.detail;
            (refusal.into_api_error().not_sent(), detail)
        }
        RequestError::Disconnected => (
            ApiError::bad_gateway("device disconnected"),
            "device disconnected",
        ),
        RequestError::Busy => (
            ApiError::unavailable("device busy")
                .retrying(BUSY_RETRY_AFTER_MS)
                .not_sent(),
            "device busy",
        ),
        RequestError::SendTimeout => (
            ApiError::gateway_timeout("device timeout"),
            "device timeout",
        ),
        RequestError::ReplyTimeout => (
            ApiError::gateway_timeout("device did not answer"),
            "the device accepted the request and did not answer inside the console's bound; \
             it may still be working on it",
        ),
    };
    TransportFailure { error, detail }
}

impl TransportFailure {
    pub(super) fn status(&self) -> StatusCode {
        self.error.status()
    }

    pub(super) fn into_response(self) -> Response {
        self.error.into_response()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::http::header;
    use serde_json::Value;

    #[tokio::test]
    async fn tool_outcomes_pre_send_proof_is_explicit_and_unknown_outcomes_have_none() {
        for (error, expected) in [
            (RequestError::Offline, Some("not_sent")),
            (RequestError::Busy, Some("not_sent")),
            (RequestError::Disconnected, None),
            (RequestError::SendTimeout, None),
            (RequestError::ReplyTimeout, None),
        ] {
            let response = failure_for(error, LinkState::Reconnecting, 1_000).into_response();
            let bytes = axum::body::to_bytes(response.into_body(), 4096)
                .await
                .unwrap();
            let body: Value = serde_json::from_slice(&bytes).unwrap();
            assert_eq!(
                body.get("delivery").and_then(Value::as_str),
                expected,
                "{body}"
            );
        }
    }

    /// The `Retry-After` a failure carries, read off the rendered response (the shared
    /// `summrise_control::ApiError` keeps its retry delay private, as the wire keeps it in a header).
    fn retry_after(failure: TransportFailure) -> Option<String> {
        failure
            .into_response()
            .headers()
            .get(header::RETRY_AFTER)
            .and_then(|value| value.to_str().ok())
            .map(str::to_owned)
    }

    #[test]
    fn transport_failures_map_to_the_status_contract() {
        let now = 1_000_000_000_000;
        let offline = failure_for(
            RequestError::Offline,
            LinkState::NotConnected {
                since_ms: Some(now - 5 * 3_600_000),
            },
            now,
        );
        assert_eq!(offline.status(), StatusCode::SERVICE_UNAVAILABLE);
        assert_eq!(offline.error.code(), "device not connected");
        assert_eq!(retry_after(offline), None);

        let reconnecting = failure_for(RequestError::Offline, LinkState::Reconnecting, now);
        assert_eq!(reconnecting.status(), StatusCode::SERVICE_UNAVAILABLE);
        assert_eq!(reconnecting.error.code(), "device reconnecting");
        assert_eq!(retry_after(reconnecting).as_deref(), Some("1"));

        let disconnected = failure_for(RequestError::Disconnected, LinkState::Reconnecting, now);
        assert_eq!(disconnected.status(), StatusCode::BAD_GATEWAY);
        assert_eq!(disconnected.error.code(), "device disconnected");
        assert_eq!(retry_after(disconnected), None);

        let busy = failure_for(RequestError::Busy, LinkState::Reconnecting, now);
        assert_eq!(busy.status(), StatusCode::SERVICE_UNAVAILABLE);
        assert_eq!(busy.error.code(), "device busy");
        assert_eq!(retry_after(busy).as_deref(), Some("1"));

        let send_timeout = failure_for(RequestError::SendTimeout, LinkState::Reconnecting, now);
        assert_eq!(send_timeout.status(), StatusCode::GATEWAY_TIMEOUT);
        assert_eq!(send_timeout.error.code(), "device timeout");
        assert_eq!(retry_after(send_timeout), None);
    }

    #[test]
    fn only_retryable_failures_carry_a_retry_after_header() {
        let now = 1_000_000_000_000;
        for error in [RequestError::Offline, RequestError::Busy] {
            let response = failure_for(error, LinkState::Reconnecting, now).into_response();
            assert!(
                response.headers().contains_key(header::RETRY_AFTER),
                "a safe retry names its delay"
            );
        }
        for error in [
            RequestError::Disconnected,
            RequestError::SendTimeout,
            RequestError::ReplyTimeout,
        ] {
            let response = failure_for(error, LinkState::Reconnecting, now).into_response();
            assert!(
                !response.headers().contains_key(header::RETRY_AFTER),
                "an unknown or timed-out outcome must not invite a blind retry"
            );
        }
        // A long silence has no retry promise: the age is the answer, not a delay.
        let offline = failure_for(
            RequestError::Offline,
            LinkState::NotConnected {
                since_ms: Some(now - 5 * 3_600_000),
            },
            now,
        );
        assert!(!offline
            .into_response()
            .headers()
            .contains_key(header::RETRY_AFTER));
    }

    #[test]
    fn the_link_sentence_has_one_state_and_the_age_of_the_last_frame() {
        let now = 1_000_000_000_000;
        let reconnecting = LinkRefusal::from_state(LinkState::Reconnecting, now);
        assert_eq!(
            reconnecting.message,
            "this machine is reconnecting; try again in a moment"
        );
        assert_eq!(reconnecting.detail, "device reconnecting");

        let away = LinkRefusal::from_state(
            LinkState::NotConnected {
                since_ms: Some(now - ((5 * 60 + 21) * 60_000)),
            },
            now,
        );
        assert_eq!(
            away.message,
            "this machine is not connected since 5h 21m ago; connect it, then try again"
        );
        assert_eq!(away.detail, "device not connected");
        assert_eq!(away.retry_after_ms, None);

        let never = LinkRefusal::from_state(LinkState::NotConnected { since_ms: None }, now);
        assert_eq!(
            never.message,
            "this machine is not connected; the console has not heard from it since it started. \
             Connect it, then try again"
        );
    }

    #[test]
    fn an_age_is_written_in_the_fleet_units() {
        assert_eq!(age_sentence(15_000), "15s");
        assert_eq!(age_sentence(7 * 60_000), "7m");
        assert_eq!(age_sentence((60 + 49) * 60_000), "1h 49m");
        assert_eq!(age_sentence(2 * 3_600_000), "2h");
        assert_eq!(age_sentence((24 + 5) * 3_600_000), "1d 5h");
    }
}
