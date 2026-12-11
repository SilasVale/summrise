//! The entry door's WebSocket decisions: who may upgrade, how big a message may be, and how often
//! a viewer may switch target.
//!
//! The entry terminates the browser's WebSocket and relays messages to the control-plane channel;
//! it never interprets the page's JSON beyond these bounds. Everything here is a pure decision so
//! the upgrade path can be tested without a socket. The relay loop itself is C3-6's `stream`
//! module's shape over the WS message queue, and is wired when C3-4's upstream exists.
#![allow(dead_code)]

use std::time::{Duration, Instant};

/// The largest WebSocket message the entry accepts from a browser.
pub(crate) const MAX_WS_MESSAGE_BYTES: usize = 64 * 1024;
/// The console's one-target-switch-per-second rule.
pub(crate) const SWITCH_MIN_INTERVAL: Duration = Duration::from_secs(1);

/// May this upgrade proceed, judged by its Origin and Fetch metadata?
///
/// A cookie-authenticated WebSocket is a cross-site request forgery target by default, so the
/// origin must be exactly the door's own `https` origin. When the browser sends no Origin (some
/// non-browser clients), `Sec-Fetch-Site: same-origin` is the only substitute accepted. `null`
/// (sandboxed or opaque origins) and every foreign origin are refused. `allowed_hosts` are the
/// door's lowercased Host allowlist.
pub(crate) fn origin_allowed(
    origin: Option<&str>,
    sec_fetch_site: Option<&str>,
    allowed_hosts: &[String],
) -> bool {
    match origin {
        Some(origin) => allowed_hosts.iter().any(|host| {
            origin
                .strip_prefix("https://")
                .is_some_and(|named| named.eq_ignore_ascii_case(host))
        }),
        None => sec_fetch_site.is_some_and(|site| site.eq_ignore_ascii_case("same-origin")),
    }
}

/// Whoever checks the upgrade's session assertion: C3-3's auth lane owns the real check
/// (cookie/session credential), and the entry handler gates the upgrade on this seam so a
/// missing or invalid assertion is refused before any socket opens. The material arrives as
/// the presented credential, never logged.
pub(crate) trait WsAssertionGate {
    /// Is this assertion (if any was presented) valid for the upgrade?
    fn valid(&self, assertion: Option<&str>) -> bool;
}

/// May this upgrade proceed: the Origin decision and the assertion must both pass.
pub(crate) fn upgrade_allowed(
    origin_ok: bool,
    assertion: Option<&str>,
    gate: &dyn WsAssertionGate,
) -> bool {
    origin_ok && gate.valid(assertion)
}

/// What the entry does with one message the browser sent.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum ClientMessage {
    /// Small enough to relay; the entry never reads further into it.
    Forward(String),
    /// Refused with a closed code, and the socket stays open.
    Refuse(&'static str),
}

/// Classify one text message from the browser by size alone.
pub(crate) fn client_message(text: String) -> ClientMessage {
    if text.len() > MAX_WS_MESSAGE_BYTES {
        ClientMessage::Refuse("entry_body_too_large")
    } else {
        ClientMessage::Forward(text)
    }
}

/// The console's switch-rate rule, kept at the entry too: the relay never trusts the sender to
/// have applied its own bound.
#[derive(Debug, Default)]
pub(crate) struct SwitchLimiter {
    last: Option<Instant>,
}

impl SwitchLimiter {
    /// Allow the first switch and then at most one per [`SWITCH_MIN_INTERVAL`].
    pub(crate) fn try_switch(&mut self, now: Instant) -> bool {
        match self.last {
            Some(last) if now.duration_since(last) < SWITCH_MIN_INTERVAL => false,
            _ => {
                self.last = Some(now);
                true
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hosts() -> Vec<String> {
        vec!["9vh.summrise.internal".to_owned()]
    }

    #[test]
    fn a_ws_upgrade_without_origin_is_refused() {
        let hosts = hosts();
        // No Origin and no same-origin Fetch metadata: refused.
        assert!(!origin_allowed(None, None, &hosts));
        // A cross-site fetch claim is no substitute for an Origin.
        assert!(!origin_allowed(None, Some("cross-site"), &hosts));
        // An opaque origin is never accepted, with or without metadata.
        assert!(!origin_allowed(Some("null"), None, &hosts));
        // A foreign origin is refused even when the fetch metadata claims same-origin.
        assert!(!origin_allowed(
            Some("https://evil.example"),
            Some("same-origin"),
            &hosts
        ));
        // The door's own https origin is accepted, case-insensitively on the host.
        assert!(origin_allowed(
            Some("https://9vh.summrise.internal"),
            None,
            &hosts
        ));
        assert!(origin_allowed(
            Some("https://9VH.Summrise.Internal"),
            None,
            &hosts
        ));
        // The scheme matters: the door is TLS-only.
        assert!(!origin_allowed(
            Some("http://9vh.summrise.internal"),
            None,
            &hosts
        ));
        // No Origin but a same-origin claim is the one accepted substitute.
        assert!(origin_allowed(None, Some("same-origin"), &hosts));
    }

    #[test]
    fn a_ws_message_over_64_kib_is_refused_without_closing_the_socket() {
        let small = "x".repeat(MAX_WS_MESSAGE_BYTES);
        assert_eq!(
            client_message(small.clone()),
            ClientMessage::Forward(small),
            "exactly the cap is still relayed"
        );
        let over = "x".repeat(MAX_WS_MESSAGE_BYTES + 1);
        assert_eq!(
            client_message(over),
            ClientMessage::Refuse("entry_body_too_large")
        );
        // The refusal is one message: a following message is still forwarded, so the caller
        // never has to close the socket.
        assert_eq!(
            client_message("{\"op\":\"switch\"}".to_owned()),
            ClientMessage::Forward("{\"op\":\"switch\"}".to_owned())
        );
    }

    #[test]
    fn an_ops_frames_target_switch_is_rate_limited() {
        let mut limiter = SwitchLimiter::default();
        let start = Instant::now();
        assert!(limiter.try_switch(start), "the first switch is free");
        assert!(
            !limiter.try_switch(start + Duration::from_millis(500)),
            "half a second later is refused"
        );
        assert!(
            limiter.try_switch(start + SWITCH_MIN_INTERVAL),
            "a full interval later is allowed"
        );
        assert!(!limiter.try_switch(start + SWITCH_MIN_INTERVAL + Duration::from_millis(1)));
    }

    #[test]
    fn a_ws_upgrade_without_a_valid_assertion_is_refused() {
        // The assertion check itself is C3-3's auth lane; this seam is what the entry
        // handler must gate the upgrade on, so a missing or invalid assertion can never
        // ride in on a good Origin.
        struct OnlyGood;
        impl WsAssertionGate for OnlyGood {
            fn valid(&self, assertion: Option<&str>) -> bool {
                assertion == Some("good")
            }
        }
        let gate = OnlyGood;
        assert!(
            !upgrade_allowed(true, None, &gate),
            "no assertion presented: refused even with a good origin"
        );
        assert!(
            !upgrade_allowed(true, Some("forged"), &gate),
            "an invalid assertion: refused"
        );
        assert!(
            upgrade_allowed(true, Some("good"), &gate),
            "good origin plus a valid assertion: the upgrade proceeds"
        );
        assert!(
            !upgrade_allowed(false, Some("good"), &gate),
            "a bad origin is refused even with a valid assertion"
        );
    }
}
