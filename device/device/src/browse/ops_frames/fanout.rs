//! The fanout: a device frame, the publisher that assigns seq/gen and suppresses
//! duplicate deliveries, and the arrivals channel the pump feeds.
//!
//! Split from `ops_frames.rs` by cluster.

use std::future::Future;
use std::time::Duration;

use serde_json::Value;
use tokio::sync::mpsc;

use super::{FallbackTier, FrameEnvelope, FrameFields, CAST_CACHE_POLL_MS};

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

#[allow(dead_code)]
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
    pub(super) fn with_poll(capacity: usize, poll: Duration) -> (FramePump, Self) {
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
