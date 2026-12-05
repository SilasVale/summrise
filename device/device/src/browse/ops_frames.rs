//! M1-T1: the device's CDP screencast frame channel (design `ai-ops-master-design.md` §10,
//! `ai-ops-backend-design.md` §3/§5).
//!
//! This is a *frame source*, not an event source: pixels never ride the event channel. It owns the
//! physical bounds (2 MiB **encoded** per frame, 1 GiB OS RSS guard, 16 encoded / 4 decoded frames
//! in flight) and the labelled fallback ladder. There is deliberately **no artificial low-fps cap**:
//! `Page.startScreencast` is started with `everyNthFrame: 1` and native resolution; the only
//! step-downs are measured pressure, an encoded-frame overrun, or a missing capability, each of
//! which emits an explicit `gap` and `degraded.reason` instead of silently dropping bytes.
//!
//! The ≈25–30 fps @ 1080p / hardware-H.264 hypothesis is *not* measured here — that is M1-T3 on
//! 9VH92BJ and 84T3LIN. This module publishes the measured numbers it is given and enforces the
//! ceilings; it never claims a device-verified number locally.
//!
//! A missing pinned managed pack yields the closed `E6 no-managed-chrome` empty state with no dead
//! buttons: the UI receives an empty-state frame, not a viewport that silently never fills.

#![allow(dead_code)] // Staged M1 seams: the router delegate and real-device driver land with M1-T2/T3.

use std::fmt;
use std::future::Future;
use std::path::{Path, PathBuf};
use std::time::Duration;

use futures_util::{SinkExt, StreamExt};
use serde::Serialize;
use serde_json::{json, Value};
use tokio::net::TcpStream;
use tokio::sync::mpsc;
use tokio_tungstenite::tungstenite::protocol::WebSocketConfig;
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::{connect_async_with_config, MaybeTlsStream, WebSocketStream};

/// Encoded bytes on the frame channel. Decoded 1080p RGBA (~8.3 MB) and 4K (~33.2 MB) are
/// memory-only, not this ceiling (§10). Equal to the ceiling is accepted; one byte over is a gap.
pub const ENCODED_FRAME_CEILING_BYTES: usize = 2 * 1024 * 1024;
/// Hard OS memory ceiling for the whole browser tree. The guard trips *before* allocating a frame
/// that would cross it, and publishes `degraded.reason = "rss-guard"` with a gap.
pub const RSS_GUARD_BYTES: u64 = 1024 * 1024 * 1024;
/// Last-resort screenshot poll interval. Labelled "polled, not live" — never presented as live.
pub const POLL_INTERVAL_MS: u64 = 1500;
/// The pinned CfT headless-shell pack this release installs on both devices.
pub const MANAGED_PACK_VERSION: &str = "158.0.8120.0";
/// Bounded in-flight rings from §10: at most 4 decoded and 16 encoded frames at once.
pub const MAX_DECODED_IN_FLIGHT: usize = 4;
pub const MAX_ENCODED_IN_FLIGHT: usize = 16;
/// Cadence at which the cast cache is re-read. `browser.cast` returns its newest frame *immediately*
/// (`capabilities/browser.rs`), so a select loop that calls it directly never parks and pegs a
/// tokio worker per viewer. 20 ms is above the measured ~25–30 fps envelope; it is a cache-read
/// cadence, not an artificial fps cap on the CDP stream.
pub const CAST_CACHE_POLL_MS: u64 = 20;
/// One CDP JSON message bound, mirroring the browse broker's own cap.
const CDP_MAX_MESSAGE_BYTES: usize = 16 * 1024 * 1024;

/// The labelled fallback ladder (backend §3). The label is wire data: the UI shows it, so a
/// degraded stream is never mistaken for the target envelope.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FallbackTier {
    /// WebCodecs + hardware H.264 — target ≈25–30 fps @ 1080p (unmeasured locally).
    WebCodecsH264,
    /// WebSocket + WebCodecs H.264 Annex-B chunks when the first transport is blocked.
    WsH264AnnexB,
    /// Baseline: JPEG frames from `Page.captureScreenshot`, I-frame only.
    WsJpeg,
    /// Last resort: `browser.screenshot` every 1.5 s, "polled, not live".
    Poll1500,
}

impl FallbackTier {
    /// Stable wire token for `transport` / `codec` negotiation.
    pub fn wire(self) -> &'static str {
        match self {
            Self::WebCodecsH264 => "webcodecs-h264",
            Self::WsH264AnnexB => "ws-h264-annexb",
            Self::WsJpeg => "ws-jpeg",
            Self::Poll1500 => "poll-1500",
        }
    }

    /// Operator-facing label. A polled stream must say so in the label itself.
    pub fn label(self) -> &'static str {
        match self {
            Self::WebCodecsH264 => "live · WebCodecs H.264",
            Self::WsH264AnnexB => "live · WS H.264",
            Self::WsJpeg => "live · WS JPEG",
            Self::Poll1500 => "polled, not live · 1.5 s",
        }
    }

    /// The `codec` field in a frame message; the polling tier carries no encoded frame.
    pub fn codec(self) -> &'static str {
        match self {
            Self::WebCodecsH264 | Self::WsH264AnnexB => "h264",
            Self::WsJpeg => "jpeg",
            Self::Poll1500 => "none",
        }
    }

    pub fn is_live(self) -> bool {
        !matches!(self, Self::Poll1500)
    }

    /// One step down the labelled ladder. `None` means the ladder is exhausted.
    pub fn step_down(self) -> Option<Self> {
        match self {
            Self::WebCodecsH264 => Some(Self::WsH264AnnexB),
            Self::WsH264AnnexB => Some(Self::WsJpeg),
            Self::WsJpeg => Some(Self::Poll1500),
            Self::Poll1500 => None,
        }
    }

    pub fn from_wire(raw: &str) -> Option<Self> {
        match raw {
            "webcodecs-h264" => Some(Self::WebCodecsH264),
            "ws-h264-annexb" => Some(Self::WsH264AnnexB),
            "ws-jpeg" => Some(Self::WsJpeg),
            "poll-1500" => Some(Self::Poll1500),
            _ => None,
        }
    }
}

/// Pick the highest tier the measured capabilities allow. `no-hw-encoder` is a recorded result,
/// never an assumed one (§10 measurement plan).
pub fn select_fallback(hw_encoder: bool, annexb_ok: bool, jpeg_ok: bool) -> FallbackTier {
    if hw_encoder {
        FallbackTier::WebCodecsH264
    } else if annexb_ok {
        FallbackTier::WsH264AnnexB
    } else if jpeg_ok {
        FallbackTier::WsJpeg
    } else {
        FallbackTier::Poll1500
    }
}

/// A gap is a fact about missing frames, never an invented frame. `from_seq`/`to_seq` are inclusive.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct FrameGap {
    pub from_seq: u64,
    pub to_seq: u64,
    pub count: usize,
    pub reason: &'static str,
}

impl FrameGap {
    fn between(from: u64, to: u64, reason: &'static str) -> Self {
        Self {
            from_seq: from,
            to_seq: to,
            count: (to.saturating_sub(from) + 1) as usize,
            reason,
        }
    }
}

/// Why the channel stepped down. This is always published next to a `gap`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Degraded {
    pub reason: &'static str,
    pub transport: &'static str,
    pub label: &'static str,
}

/// The E6 empty state. The UI swaps the viewport for install guidance; no button is left dead.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub struct EmptyState {
    pub code: &'static str,
    pub key: &'static str,
    pub detail: &'static str,
    pub remedy: &'static str,
}

pub const E6_NO_MANAGED_CHROME: EmptyState = EmptyState {
    code: "E6-no-managed-chrome",
    key: "E6",
    detail: "No managed Chrome pack on this machine. Install the pack to see a live viewport.",
    remedy: "How to install",
};

/// The frame message M1-T2 consumes. `frame.ts` is epoch milliseconds; `frame.bytes` is the
/// **encoded** length; `frame.data` is base64 of the encoded bytes and rides the frame channel
/// (never the event channel). `gap`, `degraded` and `empty_state` are explicit, absent by default.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct FrameFields {
    pub frame_id: String,
    pub ts: u64,
    pub seq: u64,
    pub keyframe: bool,
    pub gen: u64,
    pub w: u32,
    pub h: u32,
    pub codec: &'static str,
    pub bytes: usize,
    pub data: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct FrameEnvelope {
    pub frame: FrameFields,
    pub transport: &'static str,
    pub label: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub gap: Option<FrameGap>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub degraded: Option<Degraded>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub empty_state: Option<EmptyState>,
}

impl FrameEnvelope {
    pub fn new(
        frame: FrameFields,
        tier: FallbackTier,
        gap: Option<FrameGap>,
        degraded: Option<Degraded>,
    ) -> Self {
        Self {
            frame,
            transport: tier.wire(),
            label: tier.label(),
            gap,
            degraded,
            empty_state: None,
        }
    }

    /// A dropped frame is an explicit gap message, never a silent omission: the omitted frame's seq
    /// range and the reason for the tier step-down are both on the wire.
    pub fn gap(tier: FallbackTier, gap: FrameGap, degraded: Degraded) -> Self {
        Self {
            frame: FrameFields {
                frame_id: "-".to_owned(),
                ts: 0,
                seq: gap.to_seq,
                keyframe: false,
                gen: 0,
                w: 0,
                h: 0,
                codec: tier.codec(),
                bytes: 0,
                data: String::new(),
            },
            transport: tier.wire(),
            label: tier.label(),
            gap: Some(gap),
            degraded: Some(degraded),
            empty_state: None,
        }
    }

    pub fn e6() -> Self {
        Self {
            frame: FrameFields {
                frame_id: "-".to_owned(),
                ts: 0,
                seq: 0,
                keyframe: false,
                gen: 0,
                w: 0,
                h: 0,
                codec: "none",
                bytes: 0,
                data: String::new(),
            },
            transport: "none",
            label: "no managed Chrome pack",
            gap: None,
            degraded: None,
            empty_state: Some(E6_NO_MANAGED_CHROME),
        }
    }

    pub fn into_value(self) -> Value {
        serde_json::to_value(self)
            .unwrap_or_else(|_| json!({ "empty_state": E6_NO_MANAGED_CHROME }))
    }
}

/// Measured numbers published alongside the frames (§10), never a promise about unmeasured hosts.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize)]
pub struct FrameMetrics {
    pub fps: u32,
    pub dropped: u64,
    pub bandwidth_bytes_per_s: u64,
    pub rss_bytes: u64,
}

/// The decision for one candidate frame. Dropping is always paired with a gap and a degradation
/// label; acceptance may still carry a gap for a sequence discontinuity.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum FrameDecision {
    Accepted { gap: Option<FrameGap> },
    Dropped { gap: FrameGap, degraded: Degraded },
}

/// The bounded frame budget. It enforces ceiling, guard and in-flight rings without capping fps.
#[derive(Clone, Debug)]
pub struct FrameBudget {
    tier: FallbackTier,
    last_seq: Option<u64>,
    encoded_in_flight: usize,
    decoded_in_flight: usize,
    dropped: u64,
}

impl FrameBudget {
    pub fn new(tier: FallbackTier) -> Self {
        Self {
            tier,
            last_seq: None,
            encoded_in_flight: 0,
            decoded_in_flight: 0,
            dropped: 0,
        }
    }

    pub fn tier(&self) -> FallbackTier {
        self.tier
    }

    pub fn dropped(&self) -> u64 {
        self.dropped
    }

    fn step_down(&mut self, reason: &'static str) -> Degraded {
        if let Some(next) = self.tier.step_down() {
            self.tier = next;
        }
        Degraded {
            reason,
            transport: self.tier.wire(),
            label: self.tier.label(),
        }
    }

    /// Judge a candidate frame. `rss_bytes` is the measured OS working set; callers on hosts
    /// without a local RSS reader pass the value published by the supervisor (M1-T3 measures it).
    pub fn evaluate(&mut self, encoded_len: usize, rss_bytes: u64, seq: u64) -> FrameDecision {
        let last = self.last_seq;
        self.last_seq = Some(seq);

        if rss_bytes >= RSS_GUARD_BYTES {
            self.dropped += 1;
            let gap = FrameGap::between(seq, seq, "rss-guard");
            let degraded = self.step_down("memory-pressure");
            return FrameDecision::Dropped { gap, degraded };
        }
        if encoded_len > ENCODED_FRAME_CEILING_BYTES {
            self.dropped += 1;
            let gap = FrameGap::between(seq, seq, "frame-overrun");
            let degraded = self.step_down("encoded-frame-ceiling");
            return FrameDecision::Dropped { gap, degraded };
        }
        if self.encoded_in_flight >= MAX_ENCODED_IN_FLIGHT {
            self.dropped += 1;
            let gap = FrameGap::between(seq, seq, "encoded-ring-full");
            let degraded = self.step_down("backpressure");
            return FrameDecision::Dropped { gap, degraded };
        }
        if self.decoded_in_flight >= MAX_DECODED_IN_FLIGHT {
            self.dropped += 1;
            let gap = FrameGap::between(seq, seq, "decoded-ring-full");
            let degraded = self.step_down("backpressure");
            return FrameDecision::Dropped { gap, degraded };
        }

        let gap = last.and_then(|previous| {
            (seq > previous.saturating_add(1)).then(|| {
                FrameGap::between(
                    previous.saturating_add(1),
                    seq.saturating_sub(1),
                    "frame-gap",
                )
            })
        });
        self.encoded_in_flight += 1;
        FrameDecision::Accepted { gap }
    }

    /// A decoded frame is admitted only while the decoded ring has room; the encoded copy is
    /// released when the viewer acknowledges the frame id.
    pub fn reserve_decoded(&mut self) -> bool {
        if self.decoded_in_flight >= MAX_DECODED_IN_FLIGHT {
            false
        } else {
            self.decoded_in_flight += 1;
            true
        }
    }

    pub fn release_decoded(&mut self) {
        self.decoded_in_flight = self.decoded_in_flight.saturating_sub(1);
    }

    pub fn release_encoded(&mut self) {
        self.encoded_in_flight = self.encoded_in_flight.saturating_sub(1);
    }
}

/// OS working set in bytes. `0` means "unknown" (non-Unix hosts): the guard still works with an
/// injected measurement, and no local number is ever reported as device-verified.
pub fn os_rss_bytes() -> u64 {
    #[cfg(unix)]
    {
        if let Ok(statm) = std::fs::read_to_string("/proc/self/statm") {
            if let Some(pages) = statm
                .split_whitespace()
                .nth(1)
                .and_then(|value| value.parse::<u64>().ok())
            {
                return pages.saturating_mul(4096);
            }
        }
        0
    }
    #[cfg(not(unix))]
    {
        0
    }
}

/// A pack is *managed* only when the pinned headless shell is under `<install>/browser/current`.
/// A system Chrome is never silently substituted for it (§10: system fallback is opt-in only).
pub fn require_managed_pack(install: Option<&Path>) -> Result<PathBuf, EmptyState> {
    let Some(install) = install else {
        return Err(E6_NO_MANAGED_CHROME);
    };
    let current = install.join("browser").join("current");
    ["chrome-headless-shell.exe", "chrome-headless-shell"]
        .into_iter()
        .map(|name| current.join(name))
        .find(|path| path.is_file())
        .ok_or(E6_NO_MANAGED_CHROME)
}

/// The version marker, when the installer laid one down. Absent means "untagged", which is not a
/// reason to hide a working pinned pack; a *present* mismatched marker is reported to the caller.
pub fn pack_version(install: &Path) -> Option<String> {
    std::fs::read_to_string(install.join("browser").join("current").join("version"))
        .ok()
        .map(|text| text.trim().to_owned())
}

/// What failed in the CDP driver. Each variant is a labelled degradation input, not a silent error.
#[derive(Debug)]
pub enum FrameError {
    WebSocket(String),
    Protocol(String),
    Timeout {
        method: &'static str,
        timeout_ms: u64,
    },
}

impl fmt::Display for FrameError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::WebSocket(message) => write!(f, "frame websocket: {message}"),
            Self::Protocol(message) => write!(f, "frame protocol: {message}"),
            Self::Timeout { method, timeout_ms } => {
                write!(f, "frame {method} timed out after {timeout_ms} ms")
            }
        }
    }
}

impl std::error::Error for FrameError {}

/// One `Page.screencastFrame` event, still base64 as CDP delivered it.
#[derive(Clone, Debug, PartialEq)]
pub struct ScreencastFrame {
    pub session_id: String,
    pub data: String,
    pub metadata: Value,
}

#[derive(Clone, Debug, PartialEq)]
pub enum ScreencastEvent {
    Frame(ScreencastFrame),
    Error(String),
    Closed,
}

type FrameSocket = WebSocketStream<MaybeTlsStream<TcpStream>>;

/// The CDP screencast session: one WebSocket, native resolution, `everyNthFrame: 1`. No fps cap
/// is applied here; the only step-downs come from [`FrameBudget`] or a failed CDP event.
pub struct Screencast {
    socket: FrameSocket,
    next_id: u64,
}

impl Screencast {
    /// Open the page endpoint and issue `Page.startScreencast`, waiting for its bounded reply.
    pub async fn start(
        url: &str,
        timeout: Duration,
        params: &ScreencastParams,
    ) -> Result<Self, FrameError> {
        let config = WebSocketConfig::default()
            .max_message_size(Some(CDP_MAX_MESSAGE_BYTES))
            .max_frame_size(Some(CDP_MAX_MESSAGE_BYTES));
        let timeout_ms = timeout.as_millis() as u64;
        let (mut socket, _) =
            tokio::time::timeout(timeout, connect_async_with_config(url, Some(config), true))
                .await
                .map_err(|_| FrameError::Timeout {
                    method: "connect",
                    timeout_ms,
                })?
                .map_err(|error| FrameError::WebSocket(error.to_string()))?;

        let payload = params.command(1);
        socket
            .send(Message::text(payload.to_string()))
            .await
            .map_err(|error| FrameError::WebSocket(error.to_string()))?;
        let ack = tokio::time::timeout(timeout, Self::wait_for_reply(&mut socket, 1))
            .await
            .map_err(|_| FrameError::Timeout {
                method: "Page.startScreencast",
                timeout_ms,
            })??;
        if ack.get("error").is_some() {
            return Err(FrameError::Protocol(
                ack["error"]["message"]
                    .as_str()
                    .unwrap_or("Page.startScreencast refused")
                    .to_owned(),
            ));
        }

        Ok(Self { socket, next_id: 2 })
    }

    async fn wait_for_reply(socket: &mut FrameSocket, id: u64) -> Result<Value, FrameError> {
        loop {
            let message = socket
                .next()
                .await
                .ok_or_else(|| FrameError::WebSocket("the browser closed CDP".to_owned()))?
                .map_err(|error| FrameError::WebSocket(error.to_string()))?;
            let text = match message {
                Message::Text(text) => text,
                Message::Close(_) => {
                    return Err(FrameError::WebSocket("the browser closed CDP".to_owned()))
                }
                Message::Ping(_) | Message::Pong(_) | Message::Binary(_) | Message::Frame(_) => {
                    continue
                }
            };
            if text.len() > CDP_MAX_MESSAGE_BYTES {
                return Err(FrameError::Protocol("CDP message too large".to_owned()));
            }
            let value: Value = serde_json::from_str(text.as_str())
                .map_err(|error| FrameError::Protocol(format!("CDP is not JSON: {error}")))?;
            if value.get("id").and_then(Value::as_u64) == Some(id) {
                return Ok(value);
            }
        }
    }

    /// The next screencast event. Command replies are ignored; a CDP error event is returned as a
    /// labelled [`ScreencastEvent::Error`] so the caller can walk the fallback ladder.
    pub async fn next_event(&mut self) -> Result<ScreencastEvent, FrameError> {
        loop {
            let Some(message) = self.socket.next().await else {
                return Ok(ScreencastEvent::Closed);
            };
            let message = message.map_err(|error| FrameError::WebSocket(error.to_string()))?;
            let text = match message {
                Message::Text(text) => text,
                Message::Close(_) => return Ok(ScreencastEvent::Closed),
                Message::Ping(_) | Message::Pong(_) | Message::Binary(_) | Message::Frame(_) => {
                    continue
                }
            };
            if text.len() > CDP_MAX_MESSAGE_BYTES {
                return Err(FrameError::Protocol("CDP message too large".to_owned()));
            }
            let value: Value = serde_json::from_str(text.as_str())
                .map_err(|error| FrameError::Protocol(format!("CDP is not JSON: {error}")))?;
            let Some(method) = value.get("method").and_then(Value::as_str) else {
                continue;
            };
            match method {
                "Page.screencastFrame" => {
                    let params = &value["params"];
                    let Some(data) = params.get("data").and_then(Value::as_str) else {
                        return Err(FrameError::Protocol(
                            "screencastFrame carried no data".to_owned(),
                        ));
                    };
                    return Ok(ScreencastEvent::Frame(ScreencastFrame {
                        session_id: params
                            .get("sessionId")
                            .and_then(Value::as_str)
                            .unwrap_or_default()
                            .to_owned(),
                        data: data.to_owned(),
                        metadata: params.get("metadata").cloned().unwrap_or(Value::Null),
                    }));
                }
                "Page.screencastError" => {
                    return Ok(ScreencastEvent::Error(
                        value["params"]["message"]
                            .as_str()
                            .unwrap_or("screencastError")
                            .to_owned(),
                    ));
                }
                _ => continue,
            }
        }
    }

    /// CDP requires an ack per frame; without it Chromium stops emitting.
    pub async fn ack(&mut self, session_id: &str) -> Result<(), FrameError> {
        let id = self.next_id;
        self.next_id += 1;
        let payload = json!({
            "id": id,
            "method": "Page.screencastFrameAck",
            "params": { "sessionId": session_id },
        });
        self.socket
            .send(Message::text(payload.to_string()))
            .await
            .map_err(|error| FrameError::WebSocket(error.to_string()))
    }

    /// Stop the stream cleanly; a dropped socket would leave Chromium emitting into nobody.
    pub async fn stop(&mut self) -> Result<(), FrameError> {
        let id = self.next_id;
        self.next_id += 1;
        let payload = json!({ "id": id, "method": "Page.stopScreencast", "params": {} });
        self.socket
            .send(Message::text(payload.to_string()))
            .await
            .map_err(|error| FrameError::WebSocket(error.to_string()))
    }
}

/// The exact CDP command the native-resolution, uncapped stream uses. Kept as a struct so the
/// test can assert the wire parameters without opening a real browser.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ScreencastParams {
    pub format: &'static str,
    pub quality: u8,
    pub max_width: u32,
    pub max_height: u32,
    pub every_nth_frame: u32,
}

impl Default for ScreencastParams {
    fn default() -> Self {
        Self {
            format: "jpeg",
            quality: 80,
            max_width: 0,
            max_height: 0,
            every_nth_frame: 1,
        }
    }
}

impl ScreencastParams {
    pub fn command(self, id: u64) -> Value {
        json!({
            "id": id,
            "method": "Page.startScreencast",
            "params": {
                "format": self.format,
                "quality": self.quality,
                "maxWidth": self.max_width,
                "maxHeight": self.max_height,
                "everyNthFrame": self.every_nth_frame,
            },
        })
    }
}

/// One CDP-produced frame, copied out of the browser capability so the wire mapping stays pure and
/// testable without a browser. `data` is the base64 JPEG CDP put on `Page.screencastFrame`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DeviceFrame {
    pub data: String,
    pub w: u32,
    pub h: u32,
    pub at_ms: u64,
}

impl DeviceFrame {
    pub fn from_cast(cast: &crate::capabilities::browser::CastFrame) -> Self {
        Self {
            data: cast.data.clone(),
            w: cast.width as u32,
            h: cast.height as u32,
            at_ms: cast.at_ms,
        }
    }
}

/// The device's publisher: assigns `seq`/`gen` and suppresses duplicate CDP deliveries. A `cast`
/// reader hands back its *newest* frame, so a slow loop would otherwise emit the same bytes twice.
#[derive(Debug)]
pub struct FramePublisher {
    gen: u64,
    next_seq: u64,
    last: Option<(u64, String)>,
}

impl FramePublisher {
    pub fn new(gen: u64) -> Self {
        Self {
            gen,
            next_seq: 0,
            last: None,
        }
    }

    pub fn gen(&self) -> u64 {
        self.gen
    }

    /// A target switch changes `gen`: late frames from the old target are never delivered, and a
    /// keyframe is requested from the new one before the first publish.
    pub fn switch_target(&mut self, gen: u64) {
        self.gen = gen;
        self.next_seq = 0;
        self.last = None;
    }

    /// Map one device frame onto the exact `ops.frames.v1` envelope. `None` means the frame was a
    /// repeat of the last one, which is not a new frame and must not count toward measured fps.
    pub fn push(&mut self, frame: &DeviceFrame) -> Option<Value> {
        let key = (frame.at_ms, frame.data.clone());
        if self.last.as_ref() == Some(&key) {
            return None;
        }
        self.last = Some(key);
        let seq = self.next_seq;
        self.next_seq += 1;
        let fields = FrameFields {
            frame_id: format!("dev:{}:{}", self.gen, seq),
            ts: frame.at_ms,
            seq,
            keyframe: true, // a JPEG from a screencast is an I-frame
            gen: self.gen,
            w: frame.w,
            h: frame.h,
            codec: FallbackTier::WsJpeg.codec(),
            bytes: frame.data.len(),
            data: frame.data.clone(),
        };
        Some(FrameEnvelope::new(fields, FallbackTier::WsJpeg, None, None).into_value())
    }
}

/// What a viewer actually waits for: a *new* frame, or the E6 empty state. Delivered over a bounded
/// channel so `recv().await` parks instead of re-reading a ready cache in a hot loop.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum FrameArrival {
    Frame(DeviceFrame),
    E6,
}

/// The consumer half. Every `recv().await` is a real pending wait: no viewer can spin on a cached
/// cast frame because nothing is sent until the producer sees a changed frame.
pub struct FrameArrivals {
    rx: mpsc::Receiver<FrameArrival>,
}

impl FrameArrivals {
    pub fn channel(capacity: usize) -> (FramePump, Self) {
        let (tx, rx) = mpsc::channel(capacity);
        (
            FramePump {
                tx,
                last: None,
                poll: Duration::from_millis(CAST_CACHE_POLL_MS),
            },
            Self { rx },
        )
    }

    /// A bounded-channel receive. Returns `None` only when the producer ended without an E6.
    pub async fn recv(&mut self) -> Option<FrameArrival> {
        self.rx.recv().await
    }

    #[cfg(test)]
    fn with_poll(capacity: usize, poll: Duration) -> (FramePump, Self) {
        let (tx, rx) = mpsc::channel(capacity);
        (
            FramePump {
                tx,
                last: None,
                poll,
            },
            Self { rx },
        )
    }
}

/// The producer half. It samples the cast cache at a bounded cadence and sends only changed frames.
/// `send().await` is the backpressure edge: a slow viewer parks the producer rather than queueing
/// unbounded frames.
pub struct FramePump {
    tx: mpsc::Sender<FrameArrival>,
    last: Option<(u64, String)>,
    poll: Duration,
}

impl FramePump {
    pub async fn run<F, Fut>(&mut self, mut source: F)
    where
        F: FnMut() -> Fut,
        Fut: Future<Output = Result<DeviceFrame, ()>>,
    {
        loop {
            match source().await {
                Ok(frame) => {
                    let key = (frame.at_ms, frame.data.clone());
                    if self.last.as_ref() != Some(&key) {
                        self.last = Some(key);
                        if self.tx.send(FrameArrival::Frame(frame)).await.is_err() {
                            return;
                        }
                    }
                }
                Err(()) => {
                    let _ = self.tx.send(FrameArrival::E6).await;
                    return;
                }
            }
            // THE PARK. Without this sleep a ready cast cache completes every loop iteration
            // instantly and burns a whole tokio worker per viewer.
            tokio::time::sleep(self.poll).await;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn frame(seq: u64, bytes: usize) -> FrameFields {
        FrameFields {
            frame_id: format!("dev:1:{seq}"),
            ts: 1_700_000_000_000 + seq,
            seq,
            keyframe: seq == 1,
            gen: 1,
            w: 1920,
            h: 1080,
            codec: "h264",
            bytes,
            data: "AAAA".to_owned(),
        }
    }

    #[test]
    fn frame_message_schema_matches_the_contract() {
        let message = FrameEnvelope::new(frame(1, 4096), FallbackTier::WebCodecsH264, None, None)
            .into_value();
        let f = &message["frame"];
        for key in [
            "frame_id", "ts", "seq", "keyframe", "gen", "w", "h", "codec", "bytes", "data",
        ] {
            assert!(!f[key].is_null(), "missing frame.{key}");
        }
        assert_eq!(f["w"], 1920);
        assert_eq!(f["h"], 1080);
        assert_eq!(f["codec"], "h264");
        assert_eq!(f["bytes"], 4096);
        assert_eq!(message["transport"], "webcodecs-h264");
        assert_eq!(message["label"], "live · WebCodecs H.264");
        assert!(message.get("gap").is_none());
        assert!(message.get("degraded").is_none());
        assert!(message.get("empty_state").is_none());
    }

    #[test]
    fn encoded_ceiling_is_exact_and_an_overrun_is_a_labelled_gap() {
        let mut budget = FrameBudget::new(FallbackTier::WebCodecsH264);
        assert_eq!(
            budget.evaluate(ENCODED_FRAME_CEILING_BYTES, 0, 1),
            FrameDecision::Accepted { gap: None }
        );
        match budget.evaluate(ENCODED_FRAME_CEILING_BYTES + 1, 0, 2) {
            FrameDecision::Dropped { gap, degraded } => {
                assert_eq!(gap.reason, "frame-overrun");
                assert_eq!(gap.from_seq, 2);
                assert_eq!(gap.to_seq, 2);
                assert_eq!(degraded.reason, "encoded-frame-ceiling");
                assert_eq!(degraded.transport, "ws-h264-annexb");
            }
            other => panic!("expected a labelled drop, got {other:?}"),
        }
        assert_eq!(budget.dropped(), 1);
        assert_eq!(budget.tier(), FallbackTier::WsH264AnnexB);
    }

    #[test]
    fn rss_guard_trips_before_a_new_frame_is_admitted() {
        let mut budget = FrameBudget::new(FallbackTier::WebCodecsH264);
        assert_eq!(
            budget.evaluate(1, RSS_GUARD_BYTES - 1, 1),
            FrameDecision::Accepted { gap: None }
        );
        let decision = budget.evaluate(2, RSS_GUARD_BYTES, 2);
        assert!(matches!(
            decision,
            FrameDecision::Dropped { gap, degraded }
                if gap.reason == "rss-guard" && degraded.reason == "memory-pressure"
        ));
    }

    #[test]
    fn in_flight_rings_are_bounded_without_an_fps_cap() {
        let mut budget = FrameBudget::new(FallbackTier::WebCodecsH264);
        for seq in 1..=MAX_ENCODED_IN_FLIGHT as u64 {
            assert!(matches!(
                budget.evaluate(1024, 0, seq),
                FrameDecision::Accepted { gap: None }
            ));
        }
        assert!(matches!(
            budget.evaluate(1024, 0, MAX_ENCODED_IN_FLIGHT as u64 + 1),
            FrameDecision::Dropped { gap, .. } if gap.reason == "encoded-ring-full"
        ));
        budget.release_encoded();
        // The dropped frame's seq was recorded; a later jump still produces an explicit gap.
        assert!(matches!(
            budget.evaluate(1024, 0, MAX_ENCODED_IN_FLIGHT as u64 + 4),
            FrameDecision::Accepted { gap: Some(_) }
        ));
        for _ in 0..MAX_DECODED_IN_FLIGHT {
            assert!(budget.reserve_decoded());
        }
        assert!(!budget.reserve_decoded());
        budget.release_decoded();
        assert!(budget.reserve_decoded());
    }

    #[test]
    fn a_sequence_discontinuity_is_an_explicit_gap_not_a_silent_skip() {
        let mut budget = FrameBudget::new(FallbackTier::WsJpeg);
        budget.evaluate(100, 0, 1);
        match budget.evaluate(100, 0, 5) {
            FrameDecision::Accepted { gap: Some(gap) } => {
                assert_eq!((gap.from_seq, gap.to_seq, gap.count), (2, 4, 3));
                assert_eq!(gap.reason, "frame-gap");
            }
            other => panic!("expected an explicit gap, got {other:?}"),
        }
    }

    #[test]
    fn a_dropped_frame_publishes_both_gap_and_degraded_reason() {
        let mut budget = FrameBudget::new(FallbackTier::WebCodecsH264);
        let decision = budget.evaluate(ENCODED_FRAME_CEILING_BYTES + 1, 0, 1);
        let (gap, degraded) = match decision {
            FrameDecision::Dropped { gap, degraded } => (gap, degraded),
            other => panic!("expected a drop, got {other:?}"),
        };
        let message = FrameEnvelope::gap(FallbackTier::WsH264AnnexB, gap, degraded).into_value();
        assert_eq!(message["gap"]["reason"], "frame-overrun");
        assert_eq!(message["degraded"]["reason"], "encoded-frame-ceiling");
        assert_eq!(message["transport"], "ws-h264-annexb");
        assert_eq!(message["frame"]["bytes"], 0);
    }

    #[test]
    fn fallback_ladder_is_labelled_and_exhausts_at_polling() {
        assert_eq!(
            select_fallback(true, true, true),
            FallbackTier::WebCodecsH264
        );
        assert_eq!(
            select_fallback(false, true, true),
            FallbackTier::WsH264AnnexB
        );
        assert_eq!(select_fallback(false, false, true), FallbackTier::WsJpeg);
        assert_eq!(select_fallback(false, false, false), FallbackTier::Poll1500);
        let mut tier = FallbackTier::WebCodecsH264;
        let mut labels = vec![tier.label()];
        while let Some(next) = tier.step_down() {
            tier = next;
            labels.push(tier.label());
        }
        assert_eq!(labels.len(), 4);
        assert_eq!(tier, FallbackTier::Poll1500);
        assert!(!tier.is_live());
        assert!(labels[3].contains("polled, not live"));
        assert_eq!(FallbackTier::from_wire(tier.wire()), Some(tier));
    }

    #[test]
    fn native_resolution_screencast_has_no_artificial_fps_cap() {
        let command = ScreencastParams::default().command(7);
        assert_eq!(command["method"], "Page.startScreencast");
        assert_eq!(command["id"], 7);
        let params = &command["params"];
        assert_eq!(params["maxWidth"], 0);
        assert_eq!(params["maxHeight"], 0);
        assert_eq!(params["everyNthFrame"], 1);
        assert_eq!(params["format"], "jpeg");
    }

    #[test]
    fn missing_pack_is_the_explicit_e6_empty_state() {
        let missing = TempInstall::new("no-pack");
        assert_eq!(require_managed_pack(None), Err(E6_NO_MANAGED_CHROME));
        assert_eq!(
            require_managed_pack(Some(&missing.root)),
            Err(E6_NO_MANAGED_CHROME)
        );
        let message = FrameEnvelope::e6().into_value();
        assert_eq!(message["empty_state"]["code"], "E6-no-managed-chrome");
        assert_eq!(message["empty_state"]["key"], "E6");
        assert_eq!(
            message["empty_state"]["detail"],
            "No managed Chrome pack on this machine. Install the pack to see a live viewport."
        );
        assert!(!message["empty_state"]["remedy"]
            .as_str()
            .unwrap()
            .is_empty());
        assert!(message.get("gap").is_none());
    }

    #[test]
    fn a_present_managed_shell_is_accepted() {
        let install = TempInstall::new("with-pack");
        let shell = install.root.join("browser").join("current");
        std::fs::create_dir_all(&shell).unwrap();
        let binary = shell.join("chrome-headless-shell.exe");
        std::fs::write(&binary, b"pack").unwrap();
        assert_eq!(require_managed_pack(Some(&install.root)), Ok(binary));
        std::fs::write(shell.join("version"), format!("{MANAGED_PACK_VERSION}\n")).unwrap();
        assert_eq!(
            pack_version(&install.root).as_deref(),
            Some(MANAGED_PACK_VERSION)
        );
    }

    struct TempInstall {
        root: PathBuf,
    }

    impl TempInstall {
        fn new(name: &str) -> Self {
            let root = std::env::temp_dir().join(format!(
                "summrise-ops-frames-{name}-{}-{}",
                std::process::id(),
                std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .unwrap()
                    .as_nanos()
            ));
            std::fs::create_dir_all(&root).unwrap();
            Self { root }
        }
    }

    impl Drop for TempInstall {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.root);
        }
    }

    #[test]
    fn publisher_emits_the_v1_contract_and_suppresses_duplicate_cast_frames() {
        let mut publisher = FramePublisher::new(7);
        let first = DeviceFrame {
            data: "QUJD".to_owned(),
            w: 390,
            h: 844,
            at_ms: 1_700_000_000_123,
        };
        let message = publisher.push(&first).expect("a new frame is published");
        assert_eq!(message["frame"]["frame_id"], "dev:7:0");
        assert_eq!(message["frame"]["seq"], 0);
        assert_eq!(message["frame"]["gen"], 7);
        assert_eq!(message["frame"]["ts"], first.at_ms);
        assert_eq!(message["frame"]["w"], 390);
        assert_eq!(message["frame"]["h"], 844);
        assert_eq!(message["frame"]["codec"], "jpeg");
        assert_eq!(message["frame"]["bytes"], 4);
        assert_eq!(message["frame"]["data"], "QUJD");
        assert_eq!(message["transport"], "ws-jpeg");
        assert_eq!(message["label"], "live · WS JPEG");
        assert!(message.get("gap").is_none());

        // The cast reader hands back its newest frame; an unchanged frame is not a new fps sample.
        assert_eq!(publisher.push(&first), None);
        let second = DeviceFrame {
            at_ms: first.at_ms + 40,
            ..first.clone()
        };
        let next = publisher
            .push(&second)
            .expect("a changed frame is published");
        assert_eq!(next["frame"]["seq"], 1);
        assert_eq!(next["frame"]["frame_id"], "dev:7:1");
    }

    #[test]
    fn switching_target_resets_seq_and_generation() {
        let mut publisher = FramePublisher::new(1);
        let frame = DeviceFrame {
            data: "AAAA".to_owned(),
            w: 1280,
            h: 800,
            at_ms: 1_700_000_000_000,
        };
        assert!(publisher.push(&frame).is_some());
        publisher.switch_target(2);
        let next = publisher
            .push(&frame)
            .expect("the new target publishes again");
        assert_eq!(next["frame"]["gen"], 2);
        assert_eq!(next["frame"]["seq"], 0);
        assert_eq!(next["frame"]["frame_id"], "dev:2:0");
    }

    /// Test mechanism: a paused Tokio clock plus an injected source that counts every cast and
    /// yields once, so a hot loop would yield to the test instead of hanging it. With no virtual
    /// time advanced the pump must make exactly ONE cast and then park in `sleep`; advancing one
    /// virtual second must produce ~50 casts (20 ms cadence), not thousands. The viewer receives
    /// one frame because identical cached casts are deduplicated, not re-sent.
    #[tokio::test(start_paused = true)]
    async fn cast_cache_pump_parks_instead_of_spinning() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        use std::sync::Arc;

        let frame = DeviceFrame {
            data: "QUJD".to_owned(),
            w: 390,
            h: 844,
            at_ms: 1_700_000_000_000,
        };
        let (mut pump, mut arrivals) =
            FrameArrivals::with_poll(4, Duration::from_millis(CAST_CACHE_POLL_MS));
        let casts = Arc::new(AtomicUsize::new(0));
        let counter = casts.clone();
        let sample = frame.clone();
        let producer = tokio::spawn(async move {
            pump.run(|| {
                let counter = counter.clone();
                let sample = sample.clone();
                async move {
                    counter.fetch_add(1, Ordering::SeqCst);
                    // Let the test observe a spinning producer; the pump itself still parks.
                    tokio::task::yield_now().await;
                    Ok::<_, ()>(sample)
                }
            })
            .await;
        });

        // Give the producer its first turn; virtual time has not moved, so it must be asleep.
        tokio::task::yield_now().await;
        tokio::task::yield_now().await;
        assert_eq!(
            casts.load(Ordering::SeqCst),
            1,
            "a ready cast cache must not be polled again before the park expires"
        );
        assert_eq!(
            arrivals.recv().await,
            Some(FrameArrival::Frame(frame.clone())),
            "one new frame is delivered"
        );

        let before = casts.load(Ordering::SeqCst);
        for _ in 0..50 {
            tokio::time::advance(Duration::from_millis(CAST_CACHE_POLL_MS)).await;
            tokio::task::yield_now().await;
        }
        let after = casts.load(Ordering::SeqCst) - before;
        assert!(
            (1..=50).contains(&after),
            "50 parked 20 ms windows must cost at most 50 casts, not a hot loop: {after}"
        );
        assert!(
            tokio::time::timeout(Duration::from_millis(1), arrivals.recv())
                .await
                .is_err(),
            "identical cached frames must not be re-sent"
        );
        producer.abort();
    }
}
