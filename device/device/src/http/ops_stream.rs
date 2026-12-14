//! The Ops rollout mode and its literal env readings.
//!
//! [`OpsStreamMode`] parses `SUMMRISE_OPS_STREAM` once for both decisions, so the wire keys and
//! the frame plane cannot drift apart; the device console page flag reads the same literal way.
//! The routes stay in [`crate::http`].

use super::*;

/// The device-side reading of `SUMMRISE_OPS_STREAM`. One parser drives both decisions so the
/// rollout classes cannot drift apart: `on` opens the additive wire keys and the frame plane;
/// `local` opens only the frame plane (mounting the web workspace is the console lane's choice);
/// `relay` keeps its legacy frame-plane behaviour but gets no new O1 behaviour; unset, empty,
/// `off`, `OFF`, `shadow` and any malformed value are off. Matching is literal — no trimming, no
/// case folding — so no off-path byte can change.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum OpsStreamMode {
    Off,
    Local,
    On,
    Relay,
}

impl OpsStreamMode {
    pub(super) fn parse(value: Option<&str>) -> Self {
        match value {
            Some("on") => Self::On,
            Some("local") => Self::Local,
            Some("relay") => Self::Relay,
            _ => Self::Off,
        }
    }

    pub(super) fn opens_wire_keys(self) -> bool {
        matches!(self, Self::On)
    }

    pub(super) fn opens_frames(self) -> bool {
        matches!(self, Self::On | Self::Local | Self::Relay)
    }
}

/// The legacy wire shape opens only on the literal `on`; unset, empty, `off`, `OFF` and `shadow`
/// all keep the pre-M0 bytes.
pub(super) fn ops_stream_from(value: Option<&str>) -> bool {
    OpsStreamMode::parse(value).opens_wire_keys()
}

pub(super) fn ops_stream_enabled() -> bool {
    ops_stream_from(std::env::var("SUMMRISE_OPS_STREAM").ok().as_deref())
}

/// The frame plane opens on every enabled rollout stage (`local` is the stage that adds
/// `/ops/frames`; §10). The wire-shape gate above deliberately stays literal-`on` only, so this
/// separate decision never changes a pre-M0 byte on `/api/activity`.
pub(super) fn ops_frames_enabled() -> bool {
    ops_frames_enabled_for(std::env::var("SUMMRISE_OPS_STREAM").ok().as_deref())
}

pub(super) fn ops_frames_enabled_for(value: Option<&str>) -> bool {
    OpsStreamMode::parse(value).opens_frames()
}

/// The device-hosted console page on the loopback surface (C1/L3033): `SUMMRISE_DEVICE_CONSOLE_PAGE=1`
/// mounts the console-page static router under `/console-app`. Literal match, like
/// [`ops_stream_from`]: unset, empty, `0`, `off` and every other value keep the flag-off route
/// table, so no off-path byte can change.
pub(super) fn device_console_page_enabled_for(value: Option<&str>) -> bool {
    value == Some("1")
}

pub(super) fn device_console_page_enabled() -> bool {
    device_console_page_enabled_for(
        std::env::var("SUMMRISE_DEVICE_CONSOLE_PAGE")
            .ok()
            .as_deref(),
    )
}
