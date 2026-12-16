//! The transport-failure mapping: a channel failure's status, its sentence and its audit detail.
//!
//! Split from `http.rs` as the contiguous block from `TransportFailure` to its `into_response`:
//! what the console can prove about a device it could not reach ([`LinkState`], [`LinkRefusal`]),
//! the one sentence both doors render for a silence, and the mapping onto the proxy's status
//! contract. `http.rs` keeps the generic helpers (`lock`, the clock).

use super::{lock, ApiError, Inner, RETRY_AFTER_MS};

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
}

impl LinkRefusal {
    pub(super) fn from_state(state: LinkState, now_ms: u64) -> Self {
        match state {
            LinkState::Reconnecting => LinkRefusal {
                error: "device reconnecting",
                message: "this machine is reconnecting; try again in a moment".to_owned(),
                retry_after_ms: Some(RETRY_AFTER_MS),
            },
            LinkState::NotConnected { since_ms: None } => LinkRefusal {
                error: "device not connected",
                message: "this machine is not connected; the console has not heard from it since \
                          it started. Connect it, then try again"
                    .to_owned(),
                retry_after_ms: None,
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_link_sentence_has_one_state_and_the_age_of_the_last_frame() {
        let now = 1_000_000_000_000;
        let reconnecting = LinkRefusal::from_state(LinkState::Reconnecting, now);
        assert_eq!(
            reconnecting.message,
            "this machine is reconnecting; try again in a moment"
        );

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
