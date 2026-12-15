//! The Ops rollout mode and its literal env readings.
//!
//! [`OpsStreamMode`] parses `SUMMRISE_OPS_STREAM` once for both decisions, so the wire keys and
//! the frame plane cannot drift apart; the device console page flag reads the same literal way.
//! The routes stay in [`crate::http`].

// The local panel ops doors that read these flags are unmounted (Ops workspace retired);
// the literal readers stay for the entry stream lane and the page flag. TODO(S5): fold or remove.
#![allow(dead_code)]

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

/// The device-hosted console page on the loopback surface (C1/L3033, inverted by the
/// panel-retirement S1 slice): the console-page static router under `/console-app` is mounted
/// **by default** — unset, `1`, and every other value serve it. The only kill values are the
/// exact strings `0` and `off` (case-insensitive, untrimmed), for one release of rollback room;
/// anything else, including a typo'd kill value, leaves the page served and says so in the
/// slice report rather than silently keeping the old route table. The loopback semantics do
/// not move with the flag: the page bytes are public, and every panel API still gates on
/// loopback peer + panel token per request.
pub(super) fn device_console_page_enabled_for(value: Option<&str>) -> bool {
    !matches!(
        value.map(str::to_ascii_lowercase).as_deref(),
        Some("0" | "off")
    )
}

pub(super) fn device_console_page_enabled() -> bool {
    device_console_page_enabled_for(
        std::env::var("SUMMRISE_DEVICE_CONSOLE_PAGE")
            .ok()
            .as_deref(),
    )
}
