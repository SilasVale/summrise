//! `GET /ops/frames` — M1-T4's capability-gated WebSocket relay for the frame plane.
//!
//! The route is already registered by M0-T4 (`http.rs` is never reopened): it delegates here. The
//! frame plane is separate from the event plane so high-rate pixels cannot starve approvals
//! (backend §3). Every decision is checked against the `/ops` capability namespace and audited by
//! the M0-T4 middleware before this handler runs; the pure [`gate`] check is repeated here as a
//! second line of defence and is what the tests exercise directly.
//!
//! M1-T1 only built the subscriber side; this module now also owns the upstream feed: the console
//! dials the device's `ws://…/ops/frames` (capability token on the handshake), validates every
//! incoming message against the v1 contract and publishes it into one bounded hub. The relay never
//! diagnoses its own control echo as a device frame — that was the observed
//! `relay_rejected/frame_malformed`.
//!
//! Wire contract (master §6 / backend §11) is a JSON text frame:
//! `{"frame":{frame_id,ts,seq,keyframe,gen,w,h,codec,bytes,data},"transport",...,"label",...}`
//! with optional explicit `gap` and `degraded.reason`. Client → relay: `{keyframe:true}` /
//! `{pause:true|false}` / `{target:"id"}`. A missing managed pack arrives as `empty_state:E6`.
//! No frame bytes ever ride the event channel, and a redacted viewer gets a blanked frame.

#![allow(dead_code)] // The upstream device feed is attached by the M1 wiring, not by this module.

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, Weak};
use std::time::{Duration, Instant};

use axum::body::Bytes;
use axum::extract::ws::{close_code, CloseFrame, Message};
use axum::extract::{Extension, Query, State, WebSocketUpgrade};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::Json;
use ed25519_dalek::SigningKey;
use futures_util::{stream::unfold, SinkExt, StreamExt};
use serde::Deserialize;
use serde_json::{json, Value};
use tokio::sync::{broadcast, mpsc};
use tokio_tungstenite::connect_async;
use tokio_tungstenite::tungstenite::client::IntoClientRequest;
use tokio_tungstenite::tungstenite::Message as UpstreamMessage;

use super::super::{unknown_device, ApiError, AppState, LinkRefusal, WS_DEVICE_DENIED};
use super::capability::{self, Refusal};
use super::{is_ops_path, not_implemented, OpsMode, Viewer};

/// Mirror of the device's encoded-frame ceiling. Both sides enforce it; the relay never trusts a
/// sender to have applied its own bound.
pub(crate) const ENCODED_FRAME_CEILING_BYTES: usize = 2 * 1024 * 1024;
/// A frame's `data` is base64 of the encoded bytes, so the largest legal string is 4/3 the ceiling,
/// rounded up. Bounding the string (not only the reported `bytes`) is what makes the budget real: a
/// sender that under-reports `bytes` must not be able to put an unbounded payload in the hub.
pub(crate) const FRAME_DATA_CEILING_BYTES: usize = ENCODED_FRAME_CEILING_BYTES.div_ceil(3) * 4;
/// Room for the frame envelope (ids, geometry, codec, transport, label) around `data`.
const FRAME_ENVELOPE_HEADROOM_BYTES: usize = 64 * 1024;
/// The largest message the hub may ever hold. `gap` and `empty_state` are relayed without
/// `normalize`, so the upstream text itself is checked against this before it is parsed.
pub(crate) const MESSAGE_CEILING_BYTES: usize =
    FRAME_DATA_CEILING_BYTES + FRAME_ENVELOPE_HEADROOM_BYTES;
/// One feed's frame queue budget. A slow viewer lags only its own receiver; the feed keeps
/// publishing to the others.
pub(crate) const FEED_BYTE_BUDGET: usize = 16 * 1024 * 1024;
/// One feed's queue, sized by bytes rather than messages: the worst case is bounded at compile
/// time from the largest admitted message, and a full ring drops the oldest message for a slow
/// receiver (`relay_lag`), never for the feed.
pub(crate) const FEED_QUEUE_SLOTS: usize = FEED_BYTE_BUDGET / MESSAGE_CEILING_BYTES;
/// At most this many device screencasts (one feed each) are relayed at once.
pub(crate) const MAX_FEEDS: usize = 4;
/// At most this many viewers share one feed.
pub(crate) const MAX_VIEWERS_PER_FEED: usize = 8;
/// At most this many viewer sockets hold a subscription.
pub(crate) const MAX_VIEWERS_TOTAL: usize = 16;
/// How long a device target list is reused. The list is live state, so it is short; it is also the
/// rate limit for device calls, because every viewer asks through this one cache.
pub(crate) const TARGET_LIST_TTL: Duration = Duration::from_secs(2);
/// One device target-list read is bounded: a hung panel route must not hold a viewer socket.
const TARGET_LIST_TIMEOUT: Duration = Duration::from_secs(2);
/// Bound the message a target list can become.
pub(crate) const MAX_TARGETS_LISTED: usize = 64;
/// Bound on one target-list response body. The device's list is a handful of entries, so a body
/// past this is not a list worth parsing: the read is cut instead of buffered without limit.
pub(crate) const MAX_TARGET_LIST_BYTES: usize = 256 * 1024;
/// Bound on one cached target title or url. They are live page state shown as a label, not a
/// channel for an arbitrary string, so the cache holds a bounded prefix.
pub(crate) const MAX_TARGET_FIELD_CHARS: usize = 512;
/// A target switch can start a new cast on the device, so one viewer connection may switch at
/// most this often. A refused switch changes nothing: the binding and its stream stay as they
/// were.
pub(crate) const SWITCH_MIN_INTERVAL: Duration = Duration::from_secs(1);
/// Retry backoff for a dropped device stream: 1, 2, 4, 8, 16, 30 s, then 30 s.
const RETRY_DELAYS_MS: [u64; 6] = [1_000, 2_000, 4_000, 8_000, 16_000, 30_000];
// A slot must hold one message, and raising a limit must not silently raise the worst-case memory.
const _: () = assert!(FEED_QUEUE_SLOTS >= 1);
const _: () = assert!(MAX_FEEDS * FEED_QUEUE_SLOTS * MESSAGE_CEILING_BYTES <= 64 * 1024 * 1024);
/// One pending keyframe per feed is the whole policy: a second request while one is pending is
/// coalesced onto it, because the pending keyframe already satisfies it.
const UPSTREAM_CONTROL_SLOTS: usize = 1;
pub(crate) const FRAMES_PATH: &str = "/ops/frames";
const PROTOCOL: &str = "ops.frames.v1";

/// The E6 empty state relayed verbatim from the device. The UI swaps the viewport for an install
/// hint; there is no button that can be pressed to no effect.
pub(crate) fn e6_message() -> Value {
    json!({
        "empty_state": {
            "code": "E6-no-managed-chrome",
            "key": "E6",
            "detail": "No managed Chrome pack on this machine. Install the pack to see a live viewport.",
            "remedy": "How to install",
        },
        "transport": "none",
        "label": "no managed Chrome pack",
    })
}

/// The console's frame relay state, injected rather than process-global: one entry per target with
/// its device feed task, bounded hub and viewer count. Stage A is fixed-target, so every viewer
/// keys the same entry - exactly the one hub this replaces - but the state now belongs to an
/// instance, so a test can run its own without another test's frames reaching it.
pub(crate) struct FeedRegistry {
    settings: FrameFeedSettings,
    inner: Mutex<RegistryInner>,
    target_cache: tokio::sync::Mutex<TargetCache>,
    /// Serialises target-list fetches without holding the cache: a second caller waits for the
    /// first fetch and then reads its cache, instead of adding a device read of its own.
    target_fetch: tokio::sync::Mutex<()>,
}

#[derive(Default)]
struct RegistryInner {
    feeds: HashMap<String, FeedEntry>,
    viewers: usize,
    next_gen: u64,
}

struct FeedEntry {
    feed: Arc<Feed>,
    task: tokio::task::JoinHandle<()>,
}

/// A viewer request forwarded to the device on the feed's control channel. The queue is per feed,
/// not per viewer: one request serves every viewer of the target.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum UpstreamControl {
    Keyframe,
}

impl UpstreamControl {
    fn message(self) -> UpstreamMessage {
        match self {
            Self::Keyframe => UpstreamMessage::Text(json!({ "keyframe": true }).to_string()),
        }
    }
}

/// One target's frame feed: the bounded hub every viewer of that target subscribes to. The device
/// WebSocket task that publishes into it is owned by the registry entry and aborted with it.
pub(crate) struct Feed {
    target: String,
    hub: broadcast::Sender<Value>,
    viewers: AtomicUsize,
    control: mpsc::Sender<UpstreamControl>,
    /// Set before E6 is published. A viewer that subscribes concurrently either receives E6 on
    /// its own receiver or is rebound to a fresh feed; it can never join a task-less feed.
    terminal: AtomicBool,
}

impl Feed {
    /// Publish one frame message. `0` receivers is a success with no subscribers, not a failure.
    fn publish(&self, message: Value) -> usize {
        self.hub.send(message).unwrap_or(0)
    }

    fn subscribe(&self) -> broadcast::Receiver<Value> {
        self.hub.subscribe()
    }

    pub(crate) fn target(&self) -> &str {
        &self.target
    }

    /// Ask the device for one keyframe. `true` means queued or already pending - a coalesced
    /// request is satisfied by the pending one, so this is not a count of requests that reached
    /// the device. `false` means the feed is closed.
    pub(crate) fn request_keyframe(&self) -> bool {
        match self.control.try_send(UpstreamControl::Keyframe) {
            Ok(()) | Err(mpsc::error::TrySendError::Full(_)) => true,
            Err(mpsc::error::TrySendError::Closed(_)) => false,
        }
    }
}

impl super::super::Inner {
    /// The frame relay registry, for the entry stream half: `ops_frames` is this module's own
    /// field of `Inner`, and the entry dispatch (outside the `http` module tree) cannot name it.
    pub(crate) fn ops_frames_registry(&self) -> &Arc<FeedRegistry> {
        &self.ops_frames
    }

    /// The entry door's upstream receive arm (C3-6 N2 half-gate, ruling C2): a registered
    /// stream's `{keyframe}` asks that target's feed once through
    /// [`FeedRegistry::request_keyframe_for`]; `{pause}`/`{target}` register with zero
    /// forwarding - no hub state is invented here, and an unregistered stream forwards nothing.
    /// The arm lives on `Inner` here because `ops_frames` is this module's own field; the entry
    /// dispatch installs it whole.
    pub(crate) fn entry_stream_up_handler(&self) -> crate::entry::EntryStreamUpHandler {
        let registry = Arc::clone(&self.ops_frames);
        Arc::new(move |key, up| {
            let forward =
                |feed: &crate::entry::FeedKey| registry.request_keyframe_for(feed.target());
            crate::entry::stream_up_receive(key, up, &forward);
        })
    }
}

/// What health and the tests read about the registry without touching its map.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct FeedCounts {
    pub(crate) feeds: usize,
    pub(crate) viewers: usize,
}

/// One machine-scope browser target as the device's panel route reports it. The id is the only
/// field a redacted viewer ever sees; title and url are live page state.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct TargetView {
    pub(crate) id: String,
    pub(crate) title: String,
    pub(crate) url: String,
}

impl TargetView {
    /// The JSON one viewer may see. Redaction is applied here, at send time, not at the source.
    fn to_json(&self, redacted: bool) -> Value {
        if redacted {
            json!({ "id": self.id })
        } else {
            json!({ "id": self.id, "title": self.title, "url": self.url })
        }
    }
}

/// One target label field, bounded by characters (not bytes) so the cut lands on a char boundary.
fn bounded_field(value: Option<&Value>) -> String {
    value
        .and_then(Value::as_str)
        .map(|text| text.chars().take(MAX_TARGET_FIELD_CHARS).collect())
        .unwrap_or_default()
}

/// Why the device target list could not be read. Every case is a closed answer: a decision that
/// needs the list refuses rather than guessing.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum TargetError {
    /// No configured upstream, or one that is not a WebSocket URL.
    Unavailable,
    /// The console has no panel token, or the device refused the one it has.
    Unauthorized,
    /// The device answered, but not with a usable target list.
    Device,
}

impl TargetError {
    pub(crate) fn code(self) -> &'static str {
        match self {
            Self::Unavailable => "device_unreachable",
            Self::Unauthorized => "device_unauthorized",
            Self::Device => "device_error",
        }
    }
}

/// Why a viewer could not bind a target it named.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum BindRefusal {
    /// The target is not on the device's machine-scope list.
    NotAllowed,
    /// The list itself could not be read, so membership cannot be decided.
    List(TargetError),
}

impl BindRefusal {
    pub(crate) fn code(self) -> &'static str {
        match self {
            Self::NotAllowed => "target_not_allowed",
            Self::List(error) => error.code(),
        }
    }
}

/// The last good device target list and when it was read. Errors are never cached: a device that
/// comes back must be seen at once.
#[derive(Default)]
struct TargetCache {
    fetched: Option<Instant>,
    targets: Vec<TargetView>,
}

/// One viewer's hold on a feed. Dropping it is the whole unsubscribe path: the counts fall, and the
/// last viewer removes the feed and aborts its device task.
pub(crate) struct FeedSubscription {
    registry: Arc<FeedRegistry>,
    feed: Arc<Feed>,
    receiver: broadcast::Receiver<Value>,
    generation: u64,
}

impl FeedSubscription {
    pub(crate) fn feed(&self) -> &Arc<Feed> {
        &self.feed
    }

    pub(crate) fn generation(&self) -> u64 {
        self.generation
    }

    /// This subscription's hub messages as a byte stream for the entry stream half.
    ///
    /// One JSON text chunk per broadcast message. A receiver that fell behind first yields the
    /// same counted `relay_lag` gap shape the viewer socket sends, then continues with what the
    /// ring still holds. E6 (`empty_state`) is the one terminal message: it is yielded, and the
    /// stream ends after it, exactly as the viewer socket closes after forwarding it. The
    /// subscription lives inside the stream, so dropping the body is the whole unsubscribe path.
    pub(crate) fn into_stream(
        self,
    ) -> impl futures_util::Stream<Item = Result<Bytes, std::io::Error>> + Send {
        unfold((self, false), |(mut subscription, done)| async move {
            if done {
                return None;
            }
            match subscription.receiver.recv().await {
                Ok(value) => {
                    let terminal = value.get("empty_state").is_some();
                    let bytes = serde_json::to_vec(&value).ok()?;
                    Some((Ok(Bytes::from(bytes)), (subscription, terminal)))
                }
                Err(broadcast::error::RecvError::Lagged(count)) => {
                    let gap = json!({ "gap": { "count": count, "reason": "relay_lag" } });
                    let bytes = serde_json::to_vec(&gap).ok()?;
                    Some((Ok(Bytes::from(bytes)), (subscription, false)))
                }
                Err(broadcast::error::RecvError::Closed) => None,
            }
        })
    }
}

impl Drop for FeedSubscription {
    fn drop(&mut self) {
        // The lock is what makes "last viewer" exact: a concurrent subscribe waits here instead
        // of taking a subscription on a feed this drop is about to remove.
        let mut inner = self
            .registry
            .inner
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        inner.viewers = inner.viewers.saturating_sub(1);
        if self.feed.viewers.fetch_sub(1, Ordering::SeqCst) == 1 {
            // Only this feed's own entry is removed: a terminal feed is retired while its viewers
            // still hold it, and a later viewer may already own a fresh entry for the same target.
            let ours = inner
                .feeds
                .get(self.feed.target())
                .is_some_and(|entry| Arc::ptr_eq(&entry.feed, &self.feed));
            if ours {
                let entry = inner
                    .feeds
                    .remove(self.feed.target())
                    .expect("the entry was just checked");
                entry.task.abort();
            }
        }
    }
}

impl FeedRegistry {
    pub(crate) fn new(settings: FrameFeedSettings) -> Arc<Self> {
        Arc::new(Self {
            settings,
            inner: Mutex::new(RegistryInner::default()),
            target_cache: tokio::sync::Mutex::new(TargetCache::default()),
            target_fetch: tokio::sync::Mutex::new(()),
        })
    }

    pub(crate) fn settings(&self) -> &FrameFeedSettings {
        &self.settings
    }

    /// What a viewer request may bind. A fixed upstream (its URL names a target) accepts only that
    /// target; an upstream that names none is multi-target, and no target at all is an unbound
    /// list-only socket. `""` is invalid, never absent.
    pub(crate) fn validate_request(
        &self,
        requested: Option<&str>,
    ) -> Result<Option<String>, TargetRefusal> {
        if let Some(target) = requested {
            if !valid_target(target) {
                return Err(TargetRefusal::Invalid);
            }
        }
        match self.settings.target() {
            Some(fixed) => match requested {
                None => Ok(Some(fixed)),
                Some(target) if target == fixed => Ok(Some(fixed)),
                Some(_) => Err(TargetRefusal::Fixed),
            },
            None => Ok(requested.map(str::to_owned)),
        }
    }

    /// Ask one target's feed for a keyframe, once. `false` when no feed is registered for the
    /// target or it is closed: the entry stream-up arm's one forwarding edge (C3-6 N2, ruling
    /// C2), never a feed creation - an unregistered target stays unregistered.
    pub(crate) fn request_keyframe_for(&self, target: &str) -> bool {
        let inner = self
            .inner
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        inner
            .feeds
            .get(target)
            .map(|entry| entry.feed.request_keyframe())
            .unwrap_or(false)
    }

    pub(crate) fn counts(&self) -> FeedCounts {
        let inner = self
            .inner
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        FeedCounts {
            feeds: inner.feeds.len(),
            viewers: inner.viewers,
        }
    }

    /// Remove a feed whose device task ended on E6. Its viewers keep their subscriptions until
    /// they close (the E6 was already published to them); the entry itself must not outlive the
    /// task, or a viewer binding in that window would join a feed nothing can ever publish to.
    fn retire(&self, feed: &Arc<Feed>) {
        let mut inner = self
            .inner
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let ours = inner
            .feeds
            .get(feed.target())
            .is_some_and(|entry| Arc::ptr_eq(&entry.feed, feed));
        if ours {
            inner.feeds.remove(feed.target());
        }
    }

    /// The device's machine-scope browser targets, cached for [`TARGET_LIST_TTL`]. Only the
    /// configured upstream is ever asked: the base URL is derived from it and the panel token
    /// comes from configuration, never from a request.
    pub(crate) async fn list_targets(&self) -> Result<Vec<TargetView>, TargetError> {
        if let Some(cached) = self.cached_targets().await {
            return Ok(cached);
        }
        // The cache mutex is never held across the device read: concurrent viewers wait here
        // instead, and the second one finds the first one's answer in the cache.
        let _fetch = self.target_fetch.lock().await;
        if let Some(cached) = self.cached_targets().await {
            return Ok(cached);
        }
        let targets = self.fetch_targets().await?;
        let mut cache = self.target_cache.lock().await;
        cache.fetched = Some(Instant::now());
        cache.targets = targets.clone();
        Ok(targets)
    }

    /// The cached list while it is still fresh. The lock is taken, read and released here.
    async fn cached_targets(&self) -> Option<Vec<TargetView>> {
        let cache = self.target_cache.lock().await;
        let fetched = cache.fetched?;
        (fetched.elapsed() < TARGET_LIST_TTL).then(|| cache.targets.clone())
    }

    /// Read the device's target list once. The body is bounded while it streams in, and every
    /// cached string is bounded too: only the count was capped before.
    async fn fetch_targets(&self) -> Result<Vec<TargetView>, TargetError> {
        let upstream = self
            .settings
            .configured_upstream()
            .ok_or(TargetError::Unavailable)?;
        let base = http_base(upstream).ok_or(TargetError::Unavailable)?;
        let token = self
            .settings
            .panel_token()
            .ok_or(TargetError::Unauthorized)?;
        let client = reqwest::Client::builder()
            .timeout(TARGET_LIST_TIMEOUT)
            // The device's answer is final: a redirect would move the request off the configured
            // origin, so none is followed.
            .redirect(reqwest::redirect::Policy::none())
            .build()
            .map_err(|_| TargetError::Device)?;
        let mut response = client
            .get(base.to_string())
            .header("x-summrise-panel", token)
            .send()
            .await
            .map_err(|_| TargetError::Unavailable)?;
        match response.status().as_u16() {
            403 => return Err(TargetError::Unauthorized),
            status if !(200..300).contains(&status) => return Err(TargetError::Device),
            _ => {}
        }
        let mut bytes = Vec::new();
        while let Some(chunk) = response.chunk().await.map_err(|_| TargetError::Device)? {
            if bytes.len() + chunk.len() > MAX_TARGET_LIST_BYTES {
                return Err(TargetError::Device);
            }
            bytes.extend_from_slice(&chunk);
        }
        let body: Value = serde_json::from_slice(&bytes).map_err(|_| TargetError::Device)?;
        let targets: Vec<TargetView> = body
            .get("targets")
            .and_then(Value::as_array)
            .ok_or(TargetError::Device)?
            .iter()
            .filter_map(|target| {
                let id = target.get("id")?.as_str()?;
                // An id that cannot be a target is not one: it could never be bound, and keeping
                // it would only widen what this cache holds.
                if !valid_target(id) {
                    return None;
                }
                Some(TargetView {
                    id: id.to_owned(),
                    title: bounded_field(target.get("title")),
                    url: bounded_field(target.get("url")),
                })
            })
            .take(MAX_TARGETS_LISTED)
            .collect();
        Ok(targets)
    }

    /// Whether a viewer-chosen target may be dialed: it must be on the device's machine-scope
    /// list. A fixed upstream is exempt - that target is configuration, not a viewer's choice.
    pub(crate) async fn bind_allowed(&self, target: &str) -> Result<(), BindRefusal> {
        if self.settings.target().is_some() {
            return Ok(());
        }
        let targets = self.list_targets().await.map_err(BindRefusal::List)?;
        if targets.iter().any(|available| available.id == target) {
            Ok(())
        } else {
            Err(BindRefusal::NotAllowed)
        }
    }

    /// Get-or-create `target`'s feed and take a subscription on it. The lock is held for the whole
    /// decision, so two simultaneous viewers cannot dial the device twice; nothing in the guarded
    /// section awaits.
    pub(crate) fn subscribe(
        self: &Arc<Self>,
        target: &str,
        signing: &GrantSigning,
    ) -> Result<FeedSubscription, SubscribeError> {
        if !valid_target(target) {
            return Err(SubscribeError::Target(TargetRefusal::Invalid));
        }
        if let Some(fixed) = self.settings.target() {
            if target != fixed {
                return Err(SubscribeError::Target(TargetRefusal::Fixed));
            }
        }
        let mut inner = self
            .inner
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let existing = inner.feeds.get(target).map(|entry| entry.feed.clone());
        if let Some(feed) = existing.filter(|feed| !feed.terminal.load(Ordering::SeqCst)) {
            if feed.viewers.load(Ordering::SeqCst) >= MAX_VIEWERS_PER_FEED
                || inner.viewers >= MAX_VIEWERS_TOTAL
            {
                return Err(SubscribeError::ViewerLimit);
            }
            let receiver = feed.subscribe();
            feed.viewers.fetch_add(1, Ordering::SeqCst);
            inner.viewers += 1;
            inner.next_gen += 1;
            let generation = inner.next_gen;
            drop(inner);
            return Ok(FeedSubscription {
                registry: self.clone(),
                feed,
                receiver,
                generation,
            });
        }
        // A terminal feed's task is gone: its viewer saw E6 and nothing else will ever arrive.
        // Retire it and dial a fresh feed, so a new binding gets the device's terminal answer
        // (or an honest gap) instead of joining a feed that will never speak again.
        if inner
            .feeds
            .get(target)
            .is_some_and(|entry| entry.feed.terminal.load(Ordering::SeqCst))
        {
            inner.feeds.remove(target);
        }
        if inner.feeds.len() >= MAX_FEEDS {
            return Err(SubscribeError::FeedLimit);
        }
        if inner.viewers >= MAX_VIEWERS_TOTAL {
            return Err(SubscribeError::ViewerLimit);
        }
        let config = self
            .settings
            .resolve(signing)
            .map_err(SubscribeError::Config)?;
        let url = target_url(&config.url, target).map_err(SubscribeError::Target)?;
        let config = FeedConfig {
            url,
            credential: config.credential,
        };
        let (hub, _) = broadcast::channel(FEED_QUEUE_SLOTS);
        let (control, control_rx) = mpsc::channel(UPSTREAM_CONTROL_SLOTS);
        let feed = Arc::new(Feed {
            target: target.to_owned(),
            hub,
            viewers: AtomicUsize::new(0),
            control,
            terminal: AtomicBool::new(false),
        });
        // Subscribe the first viewer before the task can publish: a broadcast with no receiver
        // would drop the device's very first frame.
        let receiver = feed.subscribe();
        let task = spawn_device_feed(feed.clone(), config, control_rx, Arc::downgrade(self));
        feed.viewers.fetch_add(1, Ordering::SeqCst);
        inner.viewers += 1;
        inner.next_gen += 1;
        let generation = inner.next_gen;
        inner.feeds.insert(
            target.to_owned(),
            FeedEntry {
                feed: feed.clone(),
                task,
            },
        );
        drop(inner);
        Ok(FeedSubscription {
            registry: self.clone(),
            feed,
            receiver,
            generation,
        })
    }

    /// The entry stream half's subscription for the request's target, when one resolves.
    ///
    /// `None` when the request resolves no hub (an unbound, list-only viewer on the WS door), so
    /// the caller keeps the route's ordinary answer; the inner `Err` is the registry's closed
    /// refusal code. The target rule is the WS door's own [`Self::validate_request`], so a fixed
    /// upstream binds the same way here.
    pub(crate) fn entry_subscription(
        self: &Arc<Self>,
        app: &AppState,
        requested: Option<&str>,
    ) -> Option<Result<FeedSubscription, &'static str>> {
        let target = match self.validate_request(requested) {
            Ok(Some(target)) => target,
            Ok(None) | Err(_) => return None,
        };
        Some(
            match self.subscribe(&target, &GrantSigning::from_app(app)) {
                Ok(subscription) => Ok(subscription),
                Err(error) => Err(error.code()),
            },
        )
    }
}

#[cfg(test)]
impl FeedRegistry {
    /// Install one hub-only feed for `target`: a test publishes frames into it and reads them back
    /// through the entry stream half, with no device task and no network.
    pub(crate) fn install_test_feed(self: &Arc<Self>, target: &str) {
        let (hub, _) = broadcast::channel(FEED_QUEUE_SLOTS);
        let (control, _control_rx) = mpsc::channel(UPSTREAM_CONTROL_SLOTS);
        let feed = Arc::new(Feed {
            target: target.to_owned(),
            hub,
            viewers: AtomicUsize::new(0),
            control,
            terminal: AtomicBool::new(false),
        });
        let task = tokio::spawn(async {});
        let mut inner = self
            .inner
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        inner
            .feeds
            .insert(target.to_owned(), FeedEntry { feed, task });
    }

    /// Publish one message into an installed test feed's hub, as the device feed task would.
    pub(crate) fn publish_test(&self, target: &str, message: Value) -> usize {
        let inner = self
            .inner
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        inner
            .feeds
            .get(target)
            .map_or(0, |entry| entry.feed.publish(message))
    }

    /// Fill `target`'s hub to its per-feed viewer cap with held subscriptions, so the next
    /// subscribe is over the cap.
    pub(crate) fn fill_test_viewers(
        self: &Arc<Self>,
        app: &AppState,
        target: &str,
    ) -> Vec<FeedSubscription> {
        let signing = GrantSigning::from_app(app);
        (0..MAX_VIEWERS_PER_FEED)
            .map(|_| self.subscribe(target, &signing).expect("under the cap"))
            .collect()
    }
}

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
fn spawn_device_feed(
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

/// Why a frame message was refused at the relay.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum FrameRejection {
    Malformed(&'static str),
    Overrun { bytes: usize },
    Refused(Refusal),
}

/// Only `/ops` paths may reach the frame gate; legacy paths take the ordinary pass-through, and a
/// viewer without a read grant or with the flag off is refused explicitly.
pub(crate) fn gate(viewer: &Viewer, mode: OpsMode, path: &str) -> Result<(), Refusal> {
    if !is_ops_path(path) {
        return Err(Refusal::NoView);
    }
    capability::authorize(viewer, path, mode, false)
}

/// Validate the exact frame-message contract before relaying: the required fields and their types,
/// and the encoded ceiling. Fields the device left absent (`gap`, `degraded`) stay absent.
pub(crate) fn normalize(message: &Value) -> Result<Value, FrameRejection> {
    let frame = message
        .get("frame")
        .ok_or(FrameRejection::Malformed("frame"))?;
    for key in [
        "frame_id", "ts", "seq", "keyframe", "gen", "w", "h", "codec", "bytes", "data",
    ] {
        if frame.get(key).is_none() {
            return Err(FrameRejection::Malformed(key));
        }
    }
    frame
        .get("frame_id")
        .and_then(Value::as_str)
        .ok_or(FrameRejection::Malformed("frame_id"))?;
    frame
        .get("ts")
        .and_then(Value::as_u64)
        .ok_or(FrameRejection::Malformed("ts"))?;
    frame
        .get("seq")
        .and_then(Value::as_u64)
        .ok_or(FrameRejection::Malformed("seq"))?;
    frame
        .get("keyframe")
        .and_then(Value::as_bool)
        .ok_or(FrameRejection::Malformed("keyframe"))?;
    frame
        .get("gen")
        .and_then(Value::as_u64)
        .ok_or(FrameRejection::Malformed("gen"))?;
    for key in ["w", "h"] {
        frame
            .get(key)
            .and_then(Value::as_u64)
            .ok_or(FrameRejection::Malformed(key))?;
    }
    frame
        .get("codec")
        .and_then(Value::as_str)
        .ok_or(FrameRejection::Malformed("codec"))?;
    let bytes = frame
        .get("bytes")
        .and_then(Value::as_u64)
        .ok_or(FrameRejection::Malformed("bytes"))? as usize;
    if bytes > ENCODED_FRAME_CEILING_BYTES {
        return Err(FrameRejection::Overrun { bytes });
    }
    let data = frame
        .get("data")
        .and_then(Value::as_str)
        .ok_or(FrameRejection::Malformed("data"))?;
    if data.len() > FRAME_DATA_CEILING_BYTES {
        return Err(FrameRejection::Overrun { bytes: data.len() });
    }
    message
        .get("transport")
        .and_then(Value::as_str)
        .ok_or(FrameRejection::Malformed("transport"))?;
    message
        .get("label")
        .and_then(Value::as_str)
        .ok_or(FrameRejection::Malformed("label"))?;
    Ok(message.clone())
}

/// Redaction at publish, never at render: a redacted viewer receives a blank frame plus an explicit
/// `redacted[]` list and `blank: true`, so the UI can show a placeholder instead of a dead image.
pub(crate) fn relay_frame(viewer: &Viewer, message: &Value) -> Result<Value, FrameRejection> {
    let mut out = normalize(message)?;
    let redacted = viewer.redacted();
    let map = out
        .as_object_mut()
        .ok_or(FrameRejection::Malformed("envelope"))?;
    if redacted {
        if let Some(frame) = map.get_mut("frame").and_then(Value::as_object_mut) {
            frame.insert("data".to_owned(), json!(""));
            frame.insert("bytes".to_owned(), json!(0));
        }
        map.insert("blank".to_owned(), json!(true));
        map.insert("redacted".to_owned(), json!(["frame.data"]));
    }
    map.insert("viewer".to_owned(), json!(viewer.id));
    map.insert("transport_gate".to_owned(), json!("ops_view_granted"));
    Ok(out)
}

/// The v1 envelope is a tagged union. Classify before validating: a control ack, a `gap` or an
/// `empty_state` is NOT a frame, and treating it as one is exactly what produced the real-device
/// `gap{reason:"relay_rejected",detail:"frame_malformed"}` after a `{"keyframe":true}` request.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum WireKind {
    Frame,
    Gap,
    EmptyState,
    Control,
    Malformed(&'static str),
}

pub(crate) fn classify(value: &Value) -> WireKind {
    if value.get("empty_state").is_some() {
        return WireKind::EmptyState;
    }
    if value.get("gap").is_some() {
        return WireKind::Gap;
    }
    if value.get("frame").is_some() {
        return WireKind::Frame;
    }
    if value.get("control").is_some() || value.get("applied").is_some() {
        return WireKind::Control;
    }
    WireKind::Malformed("envelope")
}

/// One decision for both the upstream feed and the viewer socket. `None` means "deliberately not a
/// frame": pass nothing to the hub and emit no gap. Explicit gaps and E6 states pass through
/// verbatim; only a genuine frame goes through the schema gate and per-viewer redaction.
pub(crate) fn relay_message(
    viewer: &Viewer,
    value: &Value,
) -> Result<Option<Value>, FrameRejection> {
    match classify(value) {
        WireKind::Control => Ok(None),
        WireKind::Gap | WireKind::EmptyState => Ok(Some(value.clone())),
        WireKind::Frame => relay_frame(viewer, value).map(Some),
        WireKind::Malformed(key) => Err(FrameRejection::Malformed(key)),
    }
}

pub(crate) fn malformed_gap(rejection: &FrameRejection) -> Value {
    json!({ "gap": { "reason": "relay_rejected", "detail": rejection.code() } })
}

/// A polled tier must say so in the label; the UI never labels a 1.5 s poll as live.
pub(crate) fn is_live_label(label: &str) -> bool {
    !label.starts_with("polled, not live")
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Control {
    Keyframe,
    ListTargets,
    Pause(bool),
    Target(String),
}

pub(crate) fn parse_control(message: &Value) -> Option<Control> {
    if message.get("keyframe") == Some(&json!(true)) {
        return Some(Control::Keyframe);
    }
    if message.get("list_targets") == Some(&json!(true)) {
        return Some(Control::ListTargets);
    }
    if let Some(pause) = message.get("pause").and_then(Value::as_bool) {
        return Some(Control::Pause(pause));
    }
    message
        .get("target")
        .and_then(Value::as_str)
        .map(|target| Control::Target(target.to_owned()))
}

/// A target switch moves ownership, so it needs the takeover grant; a keyframe or pause request is
/// read-only. Grant checks happen again at use time, not only at subscribe (backend §5).
pub(crate) fn authorize_control(viewer: &Viewer, control: &Control) -> Result<(), Refusal> {
    match control {
        Control::Target(_) if !viewer.can(Viewer::TAKEOVER) => {
            Err(Refusal::Missing(Viewer::TAKEOVER))
        }
        _ => Ok(()),
    }
}

#[derive(Clone, Debug, Default, Deserialize)]
pub(crate) struct FrameParams {
    pub(crate) target: Option<String>,
    pub(crate) mode: Option<String>,
    pub(crate) codec: Option<String>,
    /// Never dialed. The upstream is a console setting, so this field exists only to refuse a
    /// request that names one instead of silently ignoring it.
    pub(crate) upstream: Option<String>,
}

/// Why an upstream feed could not be attached. Every case fails closed: no URL or no credential,
/// no frames.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum FeedError {
    /// The console was started without a frame upstream.
    UpstreamRequired,
    /// The console was started without a frame credential.
    TokenRequired,
    /// The request named an upstream; the console accepts only its configured one.
    UpstreamNotAllowed,
    /// The request carried the device token; the console accepts only its configured one.
    ClientToken,
    /// The request carried a console grant; the console signs its own, per attempt.
    ClientGrant,
    /// Both a device token and a device id are configured. Startup refuses this; resolve is total.
    CredentialAmbiguous,
    /// The device refused the credential on the handshake (403).
    Refused,
    /// The console could not sign a grant (an unknown tool or an impossible lifetime).
    Signing,
    /// The configured upstream did not complete the WebSocket handshake.
    Handshake,
    /// A `mcp://` device at the panel door: the scheme belongs to the service door.
    WrongDoor,
    /// The configured device is neither a bare id nor `panel://<64-hex id>`.
    MalformedDevice,
}

impl FeedError {
    pub(crate) fn code(self) -> &'static str {
        match self {
            Self::UpstreamRequired => "upstream_required",
            Self::TokenRequired => "device_token_required",
            Self::UpstreamNotAllowed => "upstream_not_allowed",
            Self::ClientToken => "device_token_not_client_supplied",
            Self::ClientGrant => "console_grant_not_client_supplied",
            Self::CredentialAmbiguous => "frame_credential_ambiguous",
            Self::Refused => "device_refused_credential",
            Self::Signing => "console_grant_signing_failed",
            Self::Handshake => "upstream_unreachable",
            Self::WrongDoor => "wrong_door",
            Self::MalformedDevice => "invalid_service_uri",
        }
    }

    /// One sentence the handler returns with the code. It never repeats a URL or a credential.
    pub(crate) fn detail(self) -> &'static str {
        match self {
            Self::UpstreamRequired => "the console has no frame upstream configured",
            Self::TokenRequired => "the console has no frame credential configured",
            Self::UpstreamNotAllowed => {
                "the upstream is a console setting; a request cannot name it"
            }
            Self::ClientToken => {
                "the device token is a console setting; a request cannot supply it"
            }
            Self::ClientGrant => {
                "the console grant is signed by the console; a request cannot supply it"
            }
            Self::CredentialAmbiguous => "the console has both a device token and a device id",
            Self::Refused => {
                "the device refused the console grant; is the console grant key pinned in that device build?"
            }
            Self::Signing => "the console could not sign a frame grant",
            Self::Handshake => "the configured upstream did not accept the handshake",
            Self::WrongDoor => {
                "mcp:// addresses an MCP service; pass panel:// or a device id"
            }
            Self::MalformedDevice => {
                "a panel address names one device id: 64 lowercase hex characters"
            }
        }
    }
}

/// The upstream handshake carries the device capability token as a header, never a URL query (a URL
/// is logged and cached). A request carrying this header is refused: the token is configured on the
/// console, and accepting one from the client would let a caller choose the credential.
pub(crate) const DEVICE_TOKEN_HEADER: &str = "x-summrise-ops-device-token";

/// The header a console grant travels in. It is the device's constant too, shared from
/// `summrise-core`, so the two ends of the signature cannot drift.
pub(crate) use summrise_core::grant::CONSOLE_GRANT_HEADER;

/// The one tool the frame route needs, as the registry names it.
const FRAME_TOOL: &str = "browser.cast";

/// How long one frame grant lives: long enough for the handshake that uses it, short enough that a
/// leaked envelope is stale almost immediately.
const GRANT_LIFETIME_S: u64 = 60;

/// What the console signs frame grants with: the operator's grant key and the console clock.
#[derive(Clone)]
pub(crate) struct GrantSigning {
    pub(crate) key: Arc<SigningKey>,
    pub(crate) now: Arc<dyn Fn() -> u64 + Send + Sync>,
    /// The workspace's grant epoch at signing time, read per grant: a revocation between two
    /// handshakes must reach the next envelope.
    pub(crate) epoch: Arc<dyn Fn() -> u64 + Send + Sync>,
}

impl GrantSigning {
    /// The signing facts a frame subscription needs, read from the console state: the same
    /// construction the viewer socket makes at its own call site.
    pub(crate) fn from_app(app: &AppState) -> Self {
        let app = app.clone();
        Self {
            key: Arc::new(app.grant_key.clone()),
            now: app.now.clone(),
            epoch: Arc::new(move || app.workspace().grant_epoch),
        }
    }
}

/// One attempt's grant signer: a fresh, single-use envelope for every handshake.
#[derive(Clone)]
pub(crate) struct GrantSigner {
    device_id: String,
    signing: GrantSigning,
}

impl std::fmt::Debug for GrantSigner {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        // The key never appears in a log line, a panic message or a gap detail.
        f.debug_struct("GrantSigner")
            .field("device_id", &self.device_id)
            .finish_non_exhaustive()
    }
}

impl GrantSigner {
    pub(crate) fn new(device_id: String, signing: GrantSigning) -> Self {
        Self { device_id, signing }
    }

    /// Sign one envelope for the next handshake attempt.
    ///
    /// A reconnect signs again: the device keeps no state to refresh, and the nonce makes the
    /// previous envelope unusable after its one admission.
    pub(crate) fn fresh(&self) -> Result<crate::grants::GrantEnvelope, crate::grants::GrantError> {
        let signed = crate::grants::sign(
            &self.signing.key,
            &self.device_id,
            vec![FRAME_TOOL.to_owned()],
            GRANT_LIFETIME_S,
            false,
            (self.signing.now)(),
            (self.signing.epoch)(),
        )?;
        Ok(crate::grants::GrantEnvelope {
            grant: signed.grant,
            signature: crate::hex::encode(&signed.signature.to_bytes()),
        })
    }
}

/// The credential a frame feed presents on the device handshake.
#[derive(Clone, Debug)]
pub(crate) enum Credential {
    /// This boot's panel token, from the operator's private file (break-glass).
    PanelToken(String),
    /// A per-attempt, frames-only console grant.
    ConsoleGrant(GrantSigner),
}

/// One resolved feed: where to dial and what to present.
#[derive(Clone, Debug)]
pub(crate) struct FeedConfig {
    pub(crate) url: String,
    pub(crate) credential: Credential,
}

/// The frame feed as the console was started with. Every fact is server configuration: nothing in
/// a request can add to, replace or read them back.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct FrameFeedSettings {
    /// The one upstream this console may dial. `None` means it relays no frames at all.
    upstream: Option<String>,
    /// The device capability token sent on that handshake, from a private file (break-glass).
    token: Option<String>,
    /// The device a signed frame grant names, instead of the token.
    device: Option<String>,
}

impl FrameFeedSettings {
    pub(crate) fn new(
        upstream: Option<String>,
        token: Option<String>,
        device: Option<String>,
    ) -> Self {
        Self {
            upstream,
            token,
            device,
        }
    }

    /// The configured upstream, if the console was started with one.
    pub(crate) fn configured_upstream(&self) -> Option<&str> {
        self.upstream.as_deref().filter(|url| !url.is_empty())
    }

    /// The device the relay was started with, in either spelling (bare id or `panel://<id>`).
    pub(crate) fn configured_device(&self) -> Option<&str> {
        self.device.as_deref().filter(|device| !device.is_empty())
    }

    /// The CDP target named by the configured upstream's `target` query, if it names one.
    ///
    /// The console dials exactly one fixed URL, so this is the only target it can honestly show a
    /// viewport: what that URL names, never a target a viewer asked for. Parsing the configured
    /// value with the same URI type the handshake uses keeps the answer about the real destination.
    pub(crate) fn target(&self) -> Option<String> {
        let uri: axum::http::Uri = self.configured_upstream()?.parse().ok()?;
        uri.query()?.split('&').find_map(|pair| {
            let (key, value) = pair.split_once('=')?;
            (key == "target" && !value.is_empty()).then(|| value.to_owned())
        })
    }

    /// This boot's panel token, when the console was started with one. The device target list is a
    /// loopback panel read, so a grant-only console has no credential for it.
    fn panel_token(&self) -> Option<&str> {
        self.token.as_deref().filter(|token| !token.is_empty())
    }

    /// Whether `candidate` is the one upstream this console may dial.
    ///
    /// The allowlist is exactly the configured value, matched exactly: a different scheme, port,
    /// path or a trailing slash is a different destination, not "close enough". The URL must also
    /// still be a dialable WebSocket URL, so a configuration that slipped past startup dials
    /// nothing.
    pub(crate) fn allows(&self, candidate: &str) -> bool {
        self.upstream.as_deref() == Some(candidate)
            && (candidate.starts_with("ws://") || candidate.starts_with("wss://"))
            && candidate.into_client_request().is_ok()
    }

    /// Resolve the feed from configuration only. Every failure is closed: no URL or no credential
    /// means no frames, never a fallback to something the request named.
    pub(crate) fn resolve(&self, signing: &GrantSigning) -> Result<FeedConfig, FeedError> {
        let url = self
            .configured_upstream()
            .ok_or(FeedError::UpstreamRequired)?;
        if !self.allows(url) {
            return Err(FeedError::UpstreamNotAllowed);
        }
        let token = self.token.as_deref().filter(|token| !token.is_empty());
        // A URI is a door spelling, not a new wire fact: the grant always names the bare id.
        let device = match self.configured_device() {
            Some(value) => Some(crate::config::panel_device(value).map_err(
                |error| match error {
                    crate::config::PanelDeviceError::WrongDoor => FeedError::WrongDoor,
                    _ => FeedError::MalformedDevice,
                },
            )?),
            None => None,
        };
        let credential = match (token, device) {
            (Some(token), None) => Credential::PanelToken(token.to_owned()),
            (None, Some(device)) => {
                Credential::ConsoleGrant(GrantSigner::new(device.to_owned(), signing.clone()))
            }
            (None, None) => return Err(FeedError::TokenRequired),
            // Startup refuses both credentials; resolve stays total rather than silently choosing.
            (Some(_), Some(_)) => return Err(FeedError::CredentialAmbiguous),
        };
        Ok(FeedConfig {
            url: url.to_owned(),
            credential,
        })
    }
}

/// One request's feed decision. Neither an upstream nor a credential named by the client is used
/// as a source: both are refused, so the only URL ever dialed and the only credential ever sent are
/// the ones startup configured.
///
/// Before that decision, a configured device is resolved once at this door: a bare id and
/// `panel://<id>` name the same machine and take the one registry authz pass. A foreign workspace
/// gets the same 404 as no machine, and an offline machine keeps the door's existing 503. No audit
/// row is added and the panel's own route and loopback gate are unchanged.
fn resolve_panel_target(app: &AppState) -> Result<Option<String>, ApiError> {
    let Some(configured) = app.ops_frames.settings().configured_device() else {
        return Ok(None);
    };
    let id = match crate::config::panel_device(configured) {
        Ok(id) => id,
        Err(error) => return Err(ApiError::bad_request(error.code()).saying(error.detail())),
    };
    match app.device_for(&app.principal(), id, WS_DEVICE_DENIED) {
        Ok(_) => {}
        Err(error) if error.status == StatusCode::NOT_FOUND => return Err(unknown_device(id)),
        Err(error) => return Err(error),
    }
    if !app.channels.online_for(&app.principal().workspace, id) {
        let now = (app.now)();
        return Err(LinkRefusal::from_state(app.link_state(id, now), now).into_api_error());
    }
    Ok(Some(id.to_owned()))
}

/// One request's feed decision. Neither an upstream nor a credential named by the client is used
/// as a source: both are refused, so the only URL ever dialed and the only credential ever sent are
/// the ones startup configured.
pub(crate) fn feed_for(
    settings: &FrameFeedSettings,
    params: &FrameParams,
    headers: &HeaderMap,
    signing: &GrantSigning,
) -> Result<FeedConfig, FeedError> {
    if params.upstream.is_some() {
        return Err(FeedError::UpstreamNotAllowed);
    }
    if headers.contains_key(DEVICE_TOKEN_HEADER) {
        return Err(FeedError::ClientToken);
    }
    if headers.contains_key(CONSOLE_GRANT_HEADER) {
        return Err(FeedError::ClientGrant);
    }
    settings.resolve(signing)
}

/// The 4xx answer for a feed that could not be attached. A missing or client-supplied credential is
/// a refusal (403); a missing or client-named upstream is a bad request (400).
pub(crate) fn feed_refusal(error: FeedError) -> axum::response::Response {
    let status = match error {
        FeedError::UpstreamRequired | FeedError::UpstreamNotAllowed => StatusCode::BAD_REQUEST,
        FeedError::WrongDoor | FeedError::MalformedDevice => StatusCode::BAD_REQUEST,
        _ => StatusCode::FORBIDDEN,
    };
    (
        status,
        Json(json!({ "error": error.code(), "detail": error.detail() })),
    )
        .into_response()
}

/// Parse one upstream message under the hub's per-message ceiling. `gap` and `empty_state` are
/// relayed without `normalize`, so the bound is on the raw text, before classification.
fn bounded_upstream(text: &str) -> Result<Value, FrameRejection> {
    if text.len() > MESSAGE_CEILING_BYTES {
        return Err(FrameRejection::Overrun { bytes: text.len() });
    }
    serde_json::from_str(text).map_err(|_| FrameRejection::Malformed("json"))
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

/// The registered GET route. A plain GET keeps the M0 `not_implemented` answer (the frame channel is
/// WebSocket-only); an upgrade enters the bounded, capability-gated relay.
pub(crate) async fn handle(
    State(app): State<AppState>,
    Extension(viewer): Extension<Viewer>,
    Query(params): Query<FrameParams>,
    headers: axum::http::HeaderMap,
    upgrade: Option<WebSocketUpgrade>,
) -> Response {
    let has_bearer = headers
        .get(axum::http::header::AUTHORIZATION)
        .and_then(|value| value.to_str().ok())
        .is_some_and(|value| value.starts_with("Bearer ") && value.len() > 7);
    if let Err(refusal) = gate(&viewer, app.ops.mode, FRAMES_PATH) {
        return refusal.into_response();
    }
    if capability::authorize(&viewer, FRAMES_PATH, app.ops.mode, has_bearer).is_err() {
        return Refusal::NoView.into_response();
    }
    // The mode is a pre-upgrade decision: only `live` is served here, and an absent mode is the
    // default. `""` is refused, the same rule the device applies (device/device/src/http.rs).
    if let Some(mode) = params.mode.as_deref() {
        if mode != "live" {
            return (
                StatusCode::BAD_REQUEST,
                Json(json!({ "error": "unsupported_mode", "mode": mode })),
            )
                .into_response();
        }
    }
    if let Some(codec) = params.codec.as_deref() {
        if !matches!(codec, "h264" | "jpeg") {
            return (
                StatusCode::BAD_REQUEST,
                Json(json!({ "error": "unsupported_codec", "codec": codec })),
            )
                .into_response();
        }
    }

    // The requested target is a pre-upgrade decision too: the alphabet is checked here, and a
    // fixed upstream refuses a different target with 409 before any viewer socket opens.
    let registry = app.ops_frames.clone();
    match registry.validate_request(params.target.as_deref()) {
        Ok(_) => {}
        Err(TargetRefusal::Invalid) => {
            return (
                StatusCode::BAD_REQUEST,
                Json(json!({ "error": "target_invalid" })),
            )
                .into_response()
        }
        Err(TargetRefusal::Fixed) => {
            return (
                StatusCode::CONFLICT,
                Json(json!({ "error": "target_fixed" })),
            )
                .into_response()
        }
    }

    // A plain GET keeps M0's explicit `not_implemented` answer even when the upgrade is absent;
    // only a WebSocket subscriber needs an upstream feed and its device credential.
    // A configured device is resolved once, through this workspace's registry: the panel's own
    // route and loopback gate are untouched, and no second authz pass or call record is added.
    if let Err(error) = resolve_panel_target(&app) {
        return error.into_response();
    }
    let Some(upgrade) = upgrade else {
        return not_implemented(FRAMES_PATH);
    };
    // The upstream and its credential are startup facts. A request that names either is refused
    // before a viewer socket opens: a viewer must never appear live on a feed it chose.
    let signing = GrantSigning {
        key: Arc::new(app.grant_key.clone()),
        now: app.now.clone(),
        epoch: {
            let app = app.clone();
            Arc::new(move || app.workspace().grant_epoch)
        },
    };
    if let Err(error) = feed_for(app.ops_frames.settings(), &params, &headers, &signing) {
        return feed_refusal(error);
    }

    // One device screencast per target: the registry fans each upstream feed out to its viewers
    // and owns every feed's lifecycle.
    upgrade
        .protocols([PROTOCOL])
        .on_upgrade(move |socket| serve_viewer_socket(socket, viewer, params, registry, signing))
}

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

impl FrameRejection {
    fn code(&self) -> &'static str {
        match self {
            Self::Malformed(_) => "frame_malformed",
            Self::Overrun { .. } => "frame_overrun",
            Self::Refused(refusal) => refusal.code(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// An isolated feed hub with no device task: the bounded-queue and E6 shape tests need only the
    /// hub, and a per-test instance is why they no longer serialise against each other.
    fn test_feed() -> Arc<Feed> {
        let (hub, _) = broadcast::channel(FEED_QUEUE_SLOTS);
        let (control, _rx) = mpsc::channel(UPSTREAM_CONTROL_SLOTS);
        Arc::new(Feed {
            target: "t1".to_owned(),
            hub,
            viewers: AtomicUsize::new(0),
            control,
            terminal: AtomicBool::new(false),
        })
    }

    fn message() -> Value {
        json!({
            "frame": {
                "frame_id": "dev:1:7", "ts": 1_700_000_000_007u64, "seq": 7u64,
                "keyframe": true, "gen": 1u64, "w": 1920u64, "h": 1080u64,
                "codec": "h264", "bytes": 4096u64, "data": "AAAA",
            },
            "transport": "webcodecs-h264",
            "label": "live · WebCodecs H.264",
        })
    }

    #[test]
    fn frame_message_schema_is_enforced() {
        let ok = normalize(&message()).unwrap();
        assert_eq!(ok["frame"]["frame_id"], "dev:1:7");
        assert_eq!(ok["frame"]["bytes"], 4096);
        assert_eq!(ok["transport"], "webcodecs-h264");
        assert!(ok.get("gap").is_none());
        assert!(ok.get("degraded").is_none());

        let mut missing = message();
        missing["frame"].as_object_mut().unwrap().remove("gen");
        assert_eq!(normalize(&missing), Err(FrameRejection::Malformed("gen")));
        let mut wrong_type = message();
        wrong_type["frame"]["seq"] = json!("seven");
        assert_eq!(
            normalize(&wrong_type),
            Err(FrameRejection::Malformed("seq"))
        );
    }

    #[test]
    fn encoded_ceiling_is_enforced_at_the_relay_too() {
        let mut over = message();
        over["frame"]["bytes"] = json!(ENCODED_FRAME_CEILING_BYTES + 1);
        assert_eq!(
            normalize(&over),
            Err(FrameRejection::Overrun {
                bytes: ENCODED_FRAME_CEILING_BYTES + 1
            })
        );
        let mut edge = message();
        edge["frame"]["bytes"] = json!(ENCODED_FRAME_CEILING_BYTES);
        assert!(normalize(&edge).is_ok());
    }

    #[test]
    fn a_message_is_bounded_by_its_wire_size_not_its_reported_byte_count() {
        let mut frame = message();
        // The payload string is bounded on its own: a sender that reports one byte must not be
        // able to park an unbounded base64 string in the hub.
        frame["frame"]["data"] = json!("A".repeat(FRAME_DATA_CEILING_BYTES + 1));
        frame["frame"]["bytes"] = json!(1u64);
        assert!(matches!(
            normalize(&frame),
            Err(FrameRejection::Overrun { .. })
        ));
        // The largest legal payload plus its envelope fits one queue slot, and the worst case is
        // asserted from the message size, not from the decoded frame size.
        frame["frame"]["data"] = json!("A".repeat(FRAME_DATA_CEILING_BYTES));
        assert!(normalize(&frame).is_ok());
        assert!(
            serde_json::to_string(&frame).expect("a frame").len() <= MESSAGE_CEILING_BYTES,
            "the envelope headroom covers the worst-case frame"
        );
        // Non-frame messages (`gap`, `empty_state`) are bounded before they are parsed.
        assert!(bounded_upstream(&"x".repeat(MESSAGE_CEILING_BYTES + 1)).is_err());
        assert!(bounded_upstream(&message().to_string()).is_ok());
    }

    #[test]
    fn gap_and_degraded_are_forwarded_explicitly() {
        let mut degraded = message();
        degraded["gap"] = json!({ "from_seq": 7, "to_seq": 8, "count": 2, "reason": "frame-gap" });
        degraded["degraded"] = json!({ "reason": "memory-pressure", "transport": "ws-jpeg" });
        let out = normalize(&degraded).unwrap();
        assert_eq!(out["gap"]["reason"], "frame-gap");
        assert_eq!(out["degraded"]["reason"], "memory-pressure");
    }

    #[test]
    fn capability_gate_covers_only_ops_and_refuses_a_narrow_viewer() {
        let viewer = Viewer::default();
        assert!(gate(&viewer, OpsMode::Relay, FRAMES_PATH).is_ok());
        assert_eq!(
            gate(&viewer, OpsMode::Off, FRAMES_PATH),
            Err(Refusal::Disabled)
        );
        assert_eq!(
            gate(&viewer, OpsMode::Relay, "/events"),
            Err(Refusal::NoView)
        );
        let none = Viewer {
            id: "narrow".to_owned(),
            grants: Vec::new(),
        };
        assert_eq!(
            gate(&none, OpsMode::Relay, FRAMES_PATH),
            Err(Refusal::NoView)
        );
        assert_eq!(Refusal::NoView.code(), "capability_refused");
    }

    #[test]
    fn redacted_viewers_get_a_blank_frame_with_an_explicit_marker() {
        let redacted = Viewer::default();
        assert!(redacted.redacted());
        let out = relay_frame(&redacted, &message()).unwrap();
        assert_eq!(out["frame"]["data"], "");
        assert_eq!(out["frame"]["bytes"], 0);
        assert_eq!(out["blank"], true);
        assert_eq!(out["redacted"][0], "frame.data");

        let full = Viewer {
            id: "full".to_owned(),
            grants: vec![Viewer::VIEW.to_owned()],
        };
        let out = relay_frame(&full, &message()).unwrap();
        assert_eq!(out["frame"]["data"], "AAAA");
        assert!(out.get("blank").is_none());
    }

    #[test]
    fn fallback_labels_distinguish_live_from_polling() {
        assert!(is_live_label("live · WebCodecs H.264"));
        assert!(is_live_label("live · WS JPEG"));
        assert!(!is_live_label("polled, not live · 1.5 s"));
    }

    #[test]
    fn control_messages_are_typed_and_takeover_is_gated() {
        assert_eq!(
            parse_control(&json!({"keyframe": true})),
            Some(Control::Keyframe)
        );
        assert_eq!(
            parse_control(&json!({"pause": true})),
            Some(Control::Pause(true))
        );
        assert_eq!(
            parse_control(&json!({"target": "p1"})),
            Some(Control::Target("p1".to_owned()))
        );
        assert_eq!(parse_control(&json!({"mode": "live"})), None);
        let viewer = Viewer::default();
        assert!(authorize_control(&viewer, &Control::Keyframe).is_ok());
        assert_eq!(
            authorize_control(&viewer, &Control::Target("p1".to_owned())),
            Err(Refusal::Missing(Viewer::TAKEOVER))
        );
    }

    #[test]
    fn missing_pack_is_an_e6_empty_state_with_no_dead_button() {
        let message = e6_message();
        assert_eq!(message["empty_state"]["key"], "E6");
        assert_eq!(message["empty_state"]["code"], "E6-no-managed-chrome");
        assert!(!message["empty_state"]["remedy"]
            .as_str()
            .unwrap()
            .is_empty());
        assert!(message["empty_state"]["detail"]
            .as_str()
            .unwrap()
            .contains("No managed Chrome pack"));
        // It reaches a viewer verbatim: the UI swaps the viewport for the install hint.
        let feed = test_feed();
        let mut receiver = feed.subscribe();
        feed.publish(message);
        assert_eq!(
            receiver.try_recv().expect("the E6 empty state")["empty_state"]["key"],
            "E6"
        );
    }

    #[test]
    fn a_control_echo_is_never_a_frame_and_emits_no_malformed_gap() {
        let ack = json!({ "control": "keyframe", "applied": true, "viewer": "m1t3" });
        assert_eq!(classify(&ack), WireKind::Control);
        assert_eq!(relay_message(&Viewer::default(), &ack), Ok(None));
        // An E6 envelope also carries a placeholder `frame`; E6 must still win over the schema.
        assert_eq!(classify(&e6_message()), WireKind::EmptyState);
        assert!(relay_message(&Viewer::default(), &e6_message())
            .unwrap()
            .is_some());
        assert_eq!(
            classify(&json!({"gap":{"count":2,"reason":"relay_lag"}})),
            WireKind::Gap
        );
    }

    /// The signing context tests use: a fixed grant key and a fixed clock.
    fn signing() -> GrantSigning {
        GrantSigning {
            key: Arc::new(SigningKey::from_bytes(&[0x22; 32])),
            now: Arc::new(|| 1_700_000_000_000),
            epoch: Arc::new(|| 1),
        }
    }

    fn configured_feed() -> FrameFeedSettings {
        FrameFeedSettings::new(
            Some("ws://127.0.0.1:7738/ops/frames".to_owned()),
            Some("server-token".to_owned()),
            None,
        )
    }

    fn configured_grant_feed() -> FrameFeedSettings {
        FrameFeedSettings::new(
            Some("ws://127.0.0.1:7738/ops/frames".to_owned()),
            None,
            Some("ab".repeat(32)),
        )
    }

    /// N4: a `panel://<id>` device in the relay's config resolves to the same grant as a bare id.
    /// The device never sees the URI: it is a door spelling, not a new wire fact.
    #[test]
    fn a_panel_uri_device_resolves_to_the_same_grant_as_a_bare_id() {
        let id = "ab".repeat(32);
        let bare = FrameFeedSettings::new(
            configured_feed().configured_upstream().map(str::to_owned),
            None,
            Some(id.clone()),
        )
        .resolve(&signing())
        .expect("a bare id resolves");
        let uri = FrameFeedSettings::new(
            configured_feed().configured_upstream().map(str::to_owned),
            None,
            Some(format!("panel://{id}")),
        )
        .resolve(&signing())
        .expect("a panel URI resolves");
        let (Credential::ConsoleGrant(bare_signer), Credential::ConsoleGrant(uri_signer)) =
            (&bare.credential, &uri.credential)
        else {
            panic!("both feeds sign a grant");
        };
        assert_eq!(bare_signer.device_id, id);
        assert_eq!(uri_signer.device_id, id);
        let bare_grant = bare_signer.fresh().unwrap().grant;
        let uri_grant = uri_signer.fresh().unwrap().grant;
        assert_eq!(uri_grant.device_id, bare_grant.device_id);
        assert_eq!(uri_grant.tools, bare_grant.tools);
    }

    /// The wrong door is refused before any dial or signing, in the ADR's exact bounded words.
    #[test]
    fn an_mcp_uri_at_the_panel_relay_is_refused_with_its_door() {
        let settings = FrameFeedSettings::new(
            configured_feed().configured_upstream().map(str::to_owned),
            None,
            Some("mcp://terminal".to_owned()),
        );
        let error = settings.resolve(&signing()).expect_err("the wrong door");
        assert_eq!(error, FeedError::WrongDoor);
        assert_eq!(
            error.detail(),
            "mcp:// addresses an MCP service; pass panel:// or a device id"
        );
    }

    #[test]
    fn a_malformed_panel_device_is_a_typed_refusal() {
        for device in ["panel://", "panel://terminal", "http://x", "panel://ab"] {
            let settings = FrameFeedSettings::new(
                configured_feed().configured_upstream().map(str::to_owned),
                None,
                Some(device.to_owned()),
            );
            let error = settings.resolve(&signing()).expect_err(device);
            assert_eq!(error, FeedError::MalformedDevice, "{device}");
            assert!(!error.detail().contains(device), "no echo: {device}");
        }
    }

    #[test]
    fn ops_target_is_read_from_the_configured_upstream_only() {
        let settings = FrameFeedSettings::new(
            Some("ws://127.0.0.1:7738/ops/frames?target=cdp-1&mode=live".to_owned()),
            Some("server-token".to_owned()),
            None,
        );
        assert_eq!(settings.target().as_deref(), Some("cdp-1"));
        // No query is no target; an empty value is not a target either.
        assert_eq!(configured_feed().target(), None);
        assert_eq!(
            FrameFeedSettings::new(
                Some("ws://127.0.0.1:7738/ops/frames?target=".to_owned()),
                Some("server-token".to_owned()),
                None,
            )
            .target(),
            None
        );
        // Reading the target never widens the allowlist: the URL with its query is the one URL.
        assert!(settings.allows("ws://127.0.0.1:7738/ops/frames?target=cdp-1&mode=live"));
        assert!(!settings.allows("ws://127.0.0.1:7738/ops/frames"));
    }

    #[test]
    fn ops_client_supplied_upstream_is_refused_and_never_dialed() {
        let settings = configured_feed();
        // Both a foreign URL and a repeat of the configured one are refused: the client is never
        // the source of the upstream, even when it guesses right.
        for requested in [
            "ws://evil.example/ops/frames",
            "ws://127.0.0.1:7738/ops/frames",
            "ws://127.0.0.1:7738/ops/frames/",
        ] {
            let params = FrameParams {
                upstream: Some(requested.to_owned()),
                ..FrameParams::default()
            };
            assert_eq!(
                feed_for(&settings, &params, &HeaderMap::new(), &signing())
                    .expect_err("a client-named upstream"),
                FeedError::UpstreamNotAllowed,
                "requested={requested}"
            );
        }
    }

    #[test]
    fn ops_configured_upstream_is_the_only_one_used() {
        let settings = configured_feed();
        assert!(settings.allows("ws://127.0.0.1:7738/ops/frames"));
        // Exact match: another port, scheme or trailing slash is another destination.
        assert!(!settings.allows("ws://127.0.0.1:7739/ops/frames"));
        assert!(!settings.allows("http://127.0.0.1:7738/ops/frames"));
        assert!(!settings.allows("ws://127.0.0.1:7738/ops/frames/"));
        assert!(!settings.allows("wss://evil.example/ops/frames"));

        let feed = feed_for(
            &settings,
            &FrameParams::default(),
            &HeaderMap::new(),
            &signing(),
        )
        .expect("a configured feed");
        assert_eq!(feed.url, "ws://127.0.0.1:7738/ops/frames");
        assert!(matches!(
            feed.credential,
            Credential::PanelToken(token) if token == "server-token"
        ));
        // A console with no upstream (or no token) relays nothing; it never falls back.
        assert_eq!(
            feed_for(
                &FrameFeedSettings::default(),
                &FrameParams::default(),
                &HeaderMap::new(),
                &signing()
            )
            .expect_err("no upstream"),
            FeedError::UpstreamRequired
        );
        assert_eq!(
            FrameFeedSettings::new(
                Some("ws://127.0.0.1:7738/ops/frames".to_owned()),
                None,
                None
            )
            .resolve(&signing())
            .expect_err("no credential"),
            FeedError::TokenRequired
        );
        // An upstream that is not dialable is not in the allowlist either.
        assert_eq!(
            FrameFeedSettings::new(Some("not-a-url".to_owned()), Some("t".to_owned()), None)
                .resolve(&signing())
                .expect_err("not dialable"),
            FeedError::UpstreamNotAllowed
        );
    }

    #[test]
    fn ops_device_token_is_never_taken_from_the_client() {
        let settings = configured_feed();
        let mut headers = HeaderMap::new();
        headers.insert(
            DEVICE_TOKEN_HEADER,
            "client-token".parse().expect("a valid header value"),
        );
        assert_eq!(
            feed_for(&settings, &FrameParams::default(), &headers, &signing())
                .expect_err("a client token"),
            FeedError::ClientToken
        );
        // Repeating the configured value does not help: the header itself is refused.
        headers.insert(
            DEVICE_TOKEN_HEADER,
            "server-token".parse().expect("a valid header value"),
        );
        assert_eq!(
            feed_for(&settings, &FrameParams::default(), &headers, &signing())
                .expect_err("a client token"),
            FeedError::ClientToken
        );
        // The resolved feed always carries the server's token, never a request value.
        assert!(matches!(
            settings.resolve(&signing()).expect("a configured feed").credential,
            Credential::PanelToken(token) if token == "server-token"
        ));
        assert_eq!(
            FeedError::ClientToken.code(),
            "device_token_not_client_supplied"
        );
        assert_eq!(FeedError::UpstreamNotAllowed.code(), "upstream_not_allowed");
    }

    #[test]
    fn ops_grant_mode_names_the_device_and_signs_a_frames_only_grant() {
        let settings = configured_grant_feed();
        let feed = feed_for(
            &settings,
            &FrameParams::default(),
            &HeaderMap::new(),
            &signing(),
        )
        .expect("a grant feed");
        assert_eq!(feed.url, "ws://127.0.0.1:7738/ops/frames");
        let Credential::ConsoleGrant(signer) = feed.credential else {
            panic!("a device id must resolve to a console grant");
        };

        let first = signer.fresh().expect("a frame grant");
        assert_eq!(first.grant.device_id, "ab".repeat(32));
        assert_eq!(first.grant.tools, vec!["browser.cast".to_owned()]);
        assert!(!first.grant.allow_destructive);
        assert_eq!(first.grant.expires_at_ms, 1_700_000_000_000 + 60_000);
        assert_eq!(first.grant.nonce.len(), 32);
        // The console's signature is exactly what the device verifies against its pinned key.
        summrise_core::grant::verify(
            &first.grant,
            &first.signature,
            &signing().key.verifying_key(),
        )
        .expect("the device's verification accepts the console's grant");

        let second = signer.fresh().expect("a second frame grant");
        assert_ne!(
            first.grant.nonce, second.grant.nonce,
            "a reconnect must sign a new grant, not replay the admitted one"
        );
    }

    #[test]
    fn ops_console_grant_is_never_taken_from_the_client() {
        let settings = configured_grant_feed();
        let mut headers = HeaderMap::new();
        headers.insert(CONSOLE_GRANT_HEADER, "{}".parse().expect("a header value"));
        assert_eq!(
            feed_for(&settings, &FrameParams::default(), &headers, &signing())
                .expect_err("a client grant"),
            FeedError::ClientGrant
        );
        assert_eq!(
            FeedError::ClientGrant.code(),
            "console_grant_not_client_supplied"
        );
    }

    #[test]
    fn ops_two_credentials_are_ambiguous_not_a_silent_choice() {
        let settings = FrameFeedSettings::new(
            Some("ws://127.0.0.1:7738/ops/frames".to_owned()),
            Some("server-token".to_owned()),
            Some("ab".repeat(32)),
        );
        assert_eq!(
            settings.resolve(&signing()).expect_err("two credentials"),
            FeedError::CredentialAmbiguous
        );
    }

    #[test]
    fn a_slow_subscriber_gets_a_bounded_lag_gap() {
        let feed = test_feed();
        let mut receiver = feed.subscribe();
        for seq in 0..(FEED_QUEUE_SLOTS + 8) {
            let mut value = message();
            value["frame"]["seq"] = json!(seq);
            value["frame"]["frame_id"] = json!(format!("backpressure:{seq}"));
            feed.publish(value);
        }
        let mut saw_lag = false;
        loop {
            match receiver.try_recv() {
                Ok(_) => {}
                Err(broadcast::error::TryRecvError::Lagged(_)) => saw_lag = true,
                Err(
                    broadcast::error::TryRecvError::Empty | broadcast::error::TryRecvError::Closed,
                ) => break,
            }
        }
        assert!(
            saw_lag,
            "the byte-bounded queue must report lag, not grow unbounded"
        );
    }

    /// The frame plane's worst case is a compile-time product, not a comment: a raised feed cap or
    /// message ceiling must fail the assertion at the top of the module. This test states the
    /// arithmetic the budget is made of, so a reader sees the number without expanding the consts.
    #[test]
    fn the_64_mib_frame_budget_assertion_still_holds() {
        // Read through `black_box` so these stay runtime assertions: the invariant itself is
        // already checked at compile time at the top of the module.
        let feeds = std::hint::black_box(MAX_FEEDS);
        let slots = std::hint::black_box(FEED_QUEUE_SLOTS);
        let ceiling = std::hint::black_box(MESSAGE_CEILING_BYTES);
        let byte_budget = std::hint::black_box(FEED_BYTE_BUDGET);
        assert!(slots >= 1);
        assert_eq!(slots, byte_budget / ceiling);
        assert!(
            feeds * slots * ceiling <= 64 * 1024 * 1024,
            "{feeds} feeds x {slots} slots x {ceiling} bytes exceeds 64 MiB"
        );
    }

    fn device_frame(seq: u64, tag: &str) -> Value {
        json!({
            "frame": {
                "frame_id": format!("{tag}:{seq}"), "ts": 1_700_000_000_000u64 + seq,
                "seq": seq, "keyframe": true, "gen": 1u64, "w": 390u64, "h": 844u64,
                "codec": "jpeg", "bytes": 4u64, "data": "QUJD",
            },
            "transport": "ws-jpeg", "label": "live · WS JPEG",
        })
    }

    /// A mock device WS endpoint: counts connections, emits `frames` on each, and records the
    /// close when the console drops the feed.
    #[derive(Default)]
    struct DeviceWitness {
        connections: AtomicUsize,
        closed: AtomicUsize,
        controls: Mutex<Vec<Value>>,
        by_target: Mutex<HashMap<String, usize>>,
        list_requests: AtomicUsize,
        list_tokens: Mutex<Vec<String>>,
    }

    async fn mock_device(
        frames: Vec<Value>,
    ) -> (u16, Arc<DeviceWitness>, tokio::task::JoinHandle<()>) {
        mock_device_with_targets(frames, vec!["t1".to_owned()]).await
    }

    /// How the mock device's panel target-list route answers one request.
    #[derive(Clone)]
    enum ListBehavior {
        /// The normal answer: one row per target id.
        Targets(Vec<String>),
        /// The same answer after a delay, so a test can observe the in-flight state.
        SlowTargets(Vec<String>, std::time::Duration),
        /// A non-2xx answer.
        Status(u16),
        /// A raw 200 body.
        Body(String),
    }

    async fn mock_device_with_targets(
        frames: Vec<Value>,
        targets: Vec<String>,
    ) -> (u16, Arc<DeviceWitness>, tokio::task::JoinHandle<()>) {
        mock_device_full(frames, ListBehavior::Targets(targets)).await
    }

    async fn mock_device_full(
        frames: Vec<Value>,
        list_behavior: ListBehavior,
    ) -> (u16, Arc<DeviceWitness>, tokio::task::JoinHandle<()>) {
        use axum::extract::ws::WebSocketUpgrade;
        use axum::response::IntoResponse;
        use axum::routing::get;
        use axum::Router;

        let witness = Arc::new(DeviceWitness::default());
        let route_witness = witness.clone();
        let list_witness = witness.clone();
        let device = Router::new()
            .route(
                "/ops/frames",
                get(move |upgrade: WebSocketUpgrade, uri: axum::http::Uri| {
                    let witness = route_witness.clone();
                    let frames = frames.clone();
                    async move {
                        let target = uri
                            .query()
                            .unwrap_or_default()
                            .split('&')
                            .find_map(|pair| {
                                let (key, value) = pair.split_once('=')?;
                                (key == "target").then(|| value.to_owned())
                            })
                            .unwrap_or_default();
                        upgrade
                            .protocols([PROTOCOL])
                            .on_upgrade(move |mut socket| async move {
                                witness.connections.fetch_add(1, Ordering::SeqCst);
                                *witness.by_target.lock().unwrap().entry(target).or_default() += 1;
                                for frame in frames {
                                    if socket.send(Message::Text(frame.to_string())).await.is_err()
                                    {
                                        break;
                                    }
                                }
                                // Record viewer control requests forwarded upstream, then hold the
                                // socket until the console closes it: that close is the evidence the
                                // feed task really stopped.
                                while let Some(Ok(message)) = socket.recv().await {
                                    if let Message::Text(text) = message {
                                        if let Ok(value) = serde_json::from_str::<Value>(&text) {
                                            witness.controls.lock().unwrap().push(value);
                                        }
                                    }
                                }
                                witness.closed.fetch_add(1, Ordering::SeqCst);
                            })
                    }
                }),
            )
            // The panel read the console proxies: the same loopback listener, a plain JSON list.
            .route(
                "/api/panel/browser",
                get(move |headers: axum::http::HeaderMap| {
                    let witness = list_witness.clone();
                    let behavior = list_behavior.clone();
                    async move {
                        witness.list_requests.fetch_add(1, Ordering::SeqCst);
                        if let Some(token) = headers
                            .get("x-summrise-panel")
                            .and_then(|value| value.to_str().ok())
                        {
                            witness.list_tokens.lock().unwrap().push(token.to_owned());
                        }
                        let targets = match &behavior {
                            ListBehavior::Targets(targets)
                            | ListBehavior::SlowTargets(targets, _) => targets.clone(),
                            _ => Vec::new(),
                        };
                        let available: Vec<Value> = targets
                            .iter()
                            .map(|id| {
                                json!({
                                    "id": id,
                                    "title": format!("Title {id}"),
                                    "url": format!("https://{id}.test/"),
                                    "type": "page",
                                })
                            })
                            .collect();
                        match behavior {
                            ListBehavior::Targets(_) => {
                                axum::Json(json!({ "targets": available })).into_response()
                            }
                            ListBehavior::SlowTargets(_, delay) => {
                                tokio::time::sleep(delay).await;
                                axum::Json(json!({ "targets": available })).into_response()
                            }
                            ListBehavior::Status(status) => (
                                axum::http::StatusCode::from_u16(status).expect("a test status"),
                                "",
                            )
                                .into_response(),
                            ListBehavior::Body(body) => {
                                (axum::http::StatusCode::OK, body).into_response()
                            }
                        }
                    }
                }),
            );
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .expect("a loopback mock device");
        let port = listener.local_addr().unwrap().port();
        let server = tokio::spawn(async move {
            let _ = axum::serve(listener, device).await;
        });
        (port, witness, server)
    }

    fn registry_for(port: u16) -> Arc<FeedRegistry> {
        FeedRegistry::new(FrameFeedSettings::new(
            Some(format!("ws://127.0.0.1:{port}/ops/frames")),
            Some("device-token".to_owned()),
            None,
        ))
    }

    async fn wait_for(mut condition: impl FnMut() -> bool, what: &str) {
        for _ in 0..500 {
            if condition() {
                return;
            }
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
        panic!("timed out waiting for {what}");
    }

    type ViewerClient = tokio_tungstenite::WebSocketStream<
        tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>,
    >;

    /// A real viewer WS server around `serve_viewer_socket`, so a control test drives the same
    /// socket loop the console runs without constructing the full `AppState`.
    async fn viewer_client(
        registry: Arc<FeedRegistry>,
        viewer: Viewer,
        params: FrameParams,
    ) -> (ViewerClient, tokio::task::JoinHandle<()>) {
        use axum::extract::ws::WebSocketUpgrade;
        use axum::routing::get;
        use axum::Router;

        let viewer_route = Router::new().route(
            "/ops/frames",
            get(move |upgrade: WebSocketUpgrade| {
                let registry = registry.clone();
                let viewer = viewer.clone();
                let params = params.clone();
                async move {
                    upgrade.protocols([PROTOCOL]).on_upgrade(move |socket| {
                        serve_viewer_socket(socket, viewer, params, registry, signing())
                    })
                }
            }),
        );
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .expect("a loopback viewer socket");
        let port = listener.local_addr().unwrap().port();
        let server = tokio::spawn(async move {
            let _ = axum::serve(listener, viewer_route).await;
        });
        let mut request = format!("ws://127.0.0.1:{port}/ops/frames")
            .as_str()
            .into_client_request()
            .unwrap();
        request
            .headers_mut()
            .insert("sec-websocket-protocol", PROTOCOL.parse().unwrap());
        let (client, _) = connect_async(request).await.expect("the viewer upgrades");
        (client, server)
    }

    async fn next_json(client: &mut ViewerClient) -> Value {
        let message = tokio::time::timeout(std::time::Duration::from_secs(2), client.next())
            .await
            .expect("a relayed message within the bound")
            .expect("the viewer stream is open")
            .expect("a viewer message");
        serde_json::from_str(message.into_text().unwrap().as_str()).unwrap()
    }

    async fn next_json_within(
        client: &mut ViewerClient,
        window: std::time::Duration,
    ) -> Option<Value> {
        let message = tokio::time::timeout(window, client.next())
            .await
            .ok()??
            .ok()?;
        serde_json::from_str(message.into_text().unwrap().as_str()).ok()
    }

    #[tokio::test]
    async fn keyframe_requests_coalesce_and_report_a_closed_feed() {
        let (hub, _) = broadcast::channel(FEED_QUEUE_SLOTS);
        let (control, mut control_rx) = mpsc::channel(UPSTREAM_CONTROL_SLOTS);
        let feed = Arc::new(Feed {
            target: "t1".to_owned(),
            hub,
            viewers: AtomicUsize::new(0),
            control,
            terminal: AtomicBool::new(false),
        });
        // One slot: the second request is coalesced onto the pending one, not queued again.
        assert!(feed.request_keyframe());
        assert!(feed.request_keyframe());
        assert_eq!(control_rx.recv().await, Some(UpstreamControl::Keyframe));
        assert!(
            control_rx.try_recv().is_err(),
            "exactly one keyframe was queued"
        );
        drop(control_rx);
        assert!(
            !feed.request_keyframe(),
            "a closed feed cannot apply a request"
        );
    }

    #[tokio::test]
    async fn keyframe_control_reaches_the_device_upstream() {
        let (port, witness, device_server) = mock_device(Vec::new()).await;
        let registry = registry_for(port);
        let (mut client, viewer_server) = viewer_client(
            registry,
            Viewer::default(),
            FrameParams {
                target: Some("t1".to_owned()),
                ..FrameParams::default()
            },
        )
        .await;
        let hello = next_json(&mut client).await;
        assert_eq!(hello["hello"]["protocol"], PROTOCOL);
        assert_eq!(hello["hello"]["target"], "t1");
        assert!(hello["hello"]["gen"].as_u64().expect("a generation") > 0);
        assert_eq!(hello["hello"]["queued"], FEED_QUEUE_SLOTS);

        client
            .send(UpstreamMessage::Text(
                json!({ "keyframe": true }).to_string(),
            ))
            .await
            .expect("the viewer writes a control");
        let ack = next_json(&mut client).await;
        assert_eq!(ack["control"], "keyframe");
        assert_eq!(ack["applied"], true);

        wait_for(
            || !witness.controls.lock().unwrap().is_empty(),
            "the keyframe on the device upstream",
        )
        .await;
        assert_eq!(
            *witness.controls.lock().unwrap(),
            vec![json!({ "keyframe": true })]
        );
        drop(client);
        viewer_server.abort();
        device_server.abort();
    }

    #[tokio::test]
    async fn target_control_ack_is_honest_in_fixed_mode() {
        let (port, witness, device_server) = mock_device(Vec::new()).await;
        let registry = FeedRegistry::new(FrameFeedSettings::new(
            Some(format!("ws://127.0.0.1:{port}/ops/frames?target=cdp-1")),
            Some("device-token".to_owned()),
            None,
        ));
        let operator = Viewer {
            id: "operator".to_owned(),
            grants: vec![Viewer::REDACTED.to_owned(), Viewer::TAKEOVER.to_owned()],
        };
        let (mut client, viewer_server) =
            viewer_client(registry.clone(), operator, FrameParams::default()).await;
        assert_eq!(next_json(&mut client).await["hello"]["protocol"], PROTOCOL);

        client
            .send(UpstreamMessage::Text(
                json!({ "target": "cdp-1" }).to_string(),
            ))
            .await
            .expect("the viewer writes a control");
        let same = next_json(&mut client).await;
        assert_eq!(same["control"], "target");
        assert_eq!(same["applied"], true);
        assert_eq!(same["target"], "cdp-1");
        assert!(same["gen"].as_u64().expect("a generation") > 0);

        client
            .send(UpstreamMessage::Text(
                json!({ "target": "cdp-2" }).to_string(),
            ))
            .await
            .expect("the viewer writes a control");
        assert_eq!(
            next_json(&mut client).await,
            json!({ "control": "target", "applied": false, "reason": "target_fixed" })
        );

        wait_for(
            || witness.connections.load(Ordering::SeqCst) == 1,
            "the single device connection",
        )
        .await;
        assert_eq!(
            registry.counts(),
            FeedCounts {
                feeds: 1,
                viewers: 1
            }
        );
        drop(client);
        viewer_server.abort();
        device_server.abort();
    }

    #[tokio::test]
    async fn in_band_target_switch_needs_takeover_and_moves_the_subscription() {
        let frames = vec![
            device_frame(0, "a"),
            device_frame(1, "b"),
            device_frame(2, "c"),
        ];
        let (port, witness, device_server) =
            mock_device_with_targets(frames, vec!["t1".to_owned(), "t2".to_owned()]).await;
        let registry = registry_for(port);
        let operator = Viewer {
            id: "operator".to_owned(),
            grants: vec![Viewer::VIEW.to_owned(), Viewer::TAKEOVER.to_owned()],
        };
        let (mut client, viewer_server) = viewer_client(
            registry.clone(),
            operator,
            FrameParams {
                target: Some("t1".to_owned()),
                ..FrameParams::default()
            },
        )
        .await;
        let hello = next_json(&mut client).await;
        let first_gen = hello["hello"]["gen"].as_u64().expect("a generation");
        assert_eq!(hello["hello"]["target"], "t1");

        // A viewer without the takeover grant is refused and keeps the old binding.
        let (mut plain, plain_server) = viewer_client(
            registry.clone(),
            Viewer::default(),
            FrameParams {
                target: Some("t1".to_owned()),
                ..FrameParams::default()
            },
        )
        .await;
        assert_eq!(next_json(&mut plain).await["hello"]["target"], "t1");
        plain
            .send(UpstreamMessage::Text(json!({ "target": "t2" }).to_string()))
            .await
            .expect("the viewer writes a control");
        let refusal = loop {
            let message = next_json(&mut plain).await;
            if message.get("error").is_some() {
                break message;
            }
        };
        assert_eq!(
            refusal,
            json!({ "error": "capability_refused", "required": Viewer::TAKEOVER })
        );
        plain
            .send(UpstreamMessage::Text(
                json!({ "list_targets": true }).to_string(),
            ))
            .await
            .expect("the viewer writes a control");
        let listed = loop {
            let message = next_json(&mut plain).await;
            if message.get("targets").is_some() {
                break message;
            }
        };
        assert_eq!(listed["targets"]["current"], "t1");
        assert_eq!(
            witness.by_target.lock().unwrap().get("t2"),
            None,
            "a refused switch never dials the device"
        );
        drop(plain);
        plain_server.abort();
        wait_for(
            || {
                registry.counts()
                    == FeedCounts {
                        feeds: 1,
                        viewers: 1,
                    }
            },
            "the refused viewer's subscription to drop",
        )
        .await;

        client
            .send(UpstreamMessage::Text(json!({ "target": "t2" }).to_string()))
            .await
            .expect("the viewer writes a control");
        let ack = loop {
            let message = next_json(&mut client).await;
            if message.get("control").is_some() {
                break message;
            }
        };
        assert_eq!(ack["control"], "target");
        assert_eq!(ack["applied"], true);
        assert_eq!(ack["target"], "t2");
        let second_gen = ack["gen"].as_u64().expect("a generation");
        assert!(second_gen > first_gen, "a switch is a new generation");
        wait_for(
            || witness.by_target.lock().unwrap().get("t2") == Some(&1),
            "the t2 device connection",
        )
        .await;
        assert_eq!(
            registry.counts(),
            FeedCounts {
                feeds: 1,
                viewers: 1
            },
            "the old target's feed is released by the switch"
        );
        // Frames after the ack come from the new subscription only: the mock replays a:0, b:1,
        // c:2 on every connection, so a leaked old receiver would deliver the old remainder too.
        for expected in ["a:0", "b:1", "c:2"] {
            let frame = next_json(&mut client).await;
            assert_eq!(frame["frame"]["frame_id"], expected);
        }
        assert!(
            next_json_within(&mut client, std::time::Duration::from_millis(250))
                .await
                .is_none(),
            "no old-target frame follows the switch ack"
        );

        drop(client);
        viewer_server.abort();
        device_server.abort();
    }

    #[tokio::test]
    async fn switch_rate_limit_refuses_a_second_switch_without_changing_state() {
        let frames = vec![
            device_frame(0, "a"),
            device_frame(1, "b"),
            device_frame(2, "c"),
        ];
        let (port, witness, device_server) = mock_device_with_targets(
            frames,
            vec!["t1".to_owned(), "t2".to_owned(), "t3".to_owned()],
        )
        .await;
        let registry = registry_for(port);
        let operator = Viewer {
            id: "operator".to_owned(),
            grants: vec![Viewer::VIEW.to_owned(), Viewer::TAKEOVER.to_owned()],
        };
        let (mut client, viewer_server) = viewer_client(
            registry.clone(),
            operator,
            FrameParams {
                target: Some("t1".to_owned()),
                ..FrameParams::default()
            },
        )
        .await;
        assert_eq!(next_json(&mut client).await["hello"]["target"], "t1");

        // The first switch is allowed and moves the binding to t2.
        client
            .send(UpstreamMessage::Text(json!({ "target": "t2" }).to_string()))
            .await
            .expect("the viewer writes a control");
        let ack = loop {
            let message = next_json(&mut client).await;
            if message.get("control").is_some() {
                break message;
            }
        };
        assert_eq!(ack["applied"], true);
        assert_eq!(ack["target"], "t2");
        assert!(
            ack.get("next").is_none(),
            "a switch that applied names no next step: {ack}"
        );
        let switched_gen = ack["gen"].as_u64().expect("a generation");

        // A second switch inside the interval is refused with a code...
        client
            .send(UpstreamMessage::Text(json!({ "target": "t3" }).to_string()))
            .await
            .expect("the viewer writes a control");
        let mut relayed = Vec::new();
        let refusal = loop {
            let message = next_json(&mut client).await;
            if let Some(frame) = message.get("frame") {
                relayed.push(frame["frame_id"].as_str().expect("a frame id").to_owned());
            } else if message.get("control").is_some() {
                break message;
            }
        };
        // The whole refusal is compared, not its fields one by one: a client acts on this exact
        // shape, so an extra key in the ack or inside `next` (and any changed value) must fail.
        assert_eq!(
            refusal,
            json!({
                "control": "target",
                "applied": false,
                "reason": "target_switch_rate_limited",
                "next": {
                    "action": "wait_and_retry",
                    "hint": "a target switch may start a new cast on the device; wait a second and send the same switch again",
                    "retry_after_ms": SWITCH_MIN_INTERVAL.as_millis() as u64,
                },
            })
        );

        // ...it neither dials the new target nor replaces the subscription...
        assert_eq!(
            witness.by_target.lock().unwrap().get("t3"),
            None,
            "a refused switch never dials the device"
        );
        assert_eq!(
            registry.counts(),
            FeedCounts {
                feeds: 1,
                viewers: 1
            }
        );

        // ...and the t2 stream keeps relaying in order from where it was: no restart at a:0.
        while relayed.len() < 3 {
            let message = next_json(&mut client).await;
            if let Some(frame) = message.get("frame") {
                relayed.push(frame["frame_id"].as_str().expect("a frame id").to_owned());
            }
        }
        assert_eq!(relayed, ["a:0", "b:1", "c:2"]);

        // The binding is still t2, as the target list reports.
        client
            .send(UpstreamMessage::Text(
                json!({ "list_targets": true }).to_string(),
            ))
            .await
            .expect("the viewer writes a control");
        let listed = loop {
            let message = next_json(&mut client).await;
            if message.get("targets").is_some() {
                break message;
            }
        };
        assert_eq!(listed["targets"]["current"], "t2");

        // After the interval the same switch is allowed.
        tokio::time::sleep(SWITCH_MIN_INTERVAL + std::time::Duration::from_millis(100)).await;
        client
            .send(UpstreamMessage::Text(json!({ "target": "t3" }).to_string()))
            .await
            .expect("the viewer writes a control");
        let ack = loop {
            let message = next_json(&mut client).await;
            if message.get("control").is_some() {
                break message;
            }
        };
        assert_eq!(ack["applied"], true);
        assert_eq!(ack["target"], "t3");
        assert!(ack["gen"].as_u64().expect("a generation") > switched_gen);
        wait_for(
            || witness.by_target.lock().unwrap().get("t3") == Some(&1),
            "the t3 device connection",
        )
        .await;

        drop(client);
        viewer_server.abort();
        device_server.abort();
    }

    #[tokio::test]
    async fn two_viewers_share_one_feed_and_one_device_connection() {
        let (port, witness, server) = mock_device(Vec::new()).await;
        let registry = registry_for(port);
        let mut first = registry
            .subscribe("cdp-1", &signing())
            .expect("a configured feed");
        let mut second = registry
            .subscribe("cdp-1", &signing())
            .expect("a configured feed");
        assert_eq!(
            registry.counts(),
            FeedCounts {
                feeds: 1,
                viewers: 2
            }
        );
        assert!(Arc::ptr_eq(first.feed(), second.feed()));
        assert!(second.generation() > first.generation());
        wait_for(
            || witness.connections.load(Ordering::SeqCst) == 1,
            "the single device connection",
        )
        .await;
        // One hub fans the same frame to both viewers.
        first.feed().publish(device_frame(0, "shared"));
        assert_eq!(
            first.receiver.try_recv().expect("the first viewer")["frame"]["frame_id"],
            "shared:0"
        );
        assert_eq!(
            second.receiver.try_recv().expect("the second viewer")["frame"]["frame_id"],
            "shared:0"
        );
        drop(first);
        drop(second);
        server.abort();
    }

    #[tokio::test]
    async fn last_viewer_leaving_removes_the_feed_and_stops_the_device_task() {
        let (port, witness, server) = mock_device(Vec::new()).await;
        let registry = registry_for(port);
        let subscription = registry
            .subscribe("cdp-1", &signing())
            .expect("a configured feed");
        wait_for(
            || witness.connections.load(Ordering::SeqCst) == 1,
            "the first device connection",
        )
        .await;
        assert_eq!(
            registry.counts(),
            FeedCounts {
                feeds: 1,
                viewers: 1
            }
        );

        drop(subscription);
        assert_eq!(registry.counts(), FeedCounts::default());
        wait_for(
            || witness.closed.load(Ordering::SeqCst) == 1,
            "the device WS close",
        )
        .await;

        // A later viewer redials instead of reusing the removed feed.
        let again = registry
            .subscribe("cdp-1", &signing())
            .expect("a configured feed");
        wait_for(
            || witness.connections.load(Ordering::SeqCst) == 2,
            "the second device connection",
        )
        .await;
        assert_eq!(
            registry.counts(),
            FeedCounts {
                feeds: 1,
                viewers: 1
            }
        );
        drop(again);
        server.abort();
    }

    #[tokio::test]
    async fn the_feed_is_keyed_by_the_fixed_target() {
        let (port, _witness, server) = mock_device(Vec::new()).await;
        let registry = FeedRegistry::new(FrameFeedSettings::new(
            Some(format!("ws://127.0.0.1:{port}/ops/frames?target=cdp-1")),
            Some("device-token".to_owned()),
            None,
        ));
        let first = registry
            .subscribe("cdp-1", &signing())
            .expect("a configured feed");
        let second = registry
            .subscribe("cdp-1", &signing())
            .expect("a configured feed");
        assert_eq!(first.feed().target(), "cdp-1");
        assert!(Arc::ptr_eq(first.feed(), second.feed()));
        assert_eq!(
            registry.counts(),
            FeedCounts {
                feeds: 1,
                viewers: 2
            }
        );
        drop(first);
        drop(second);
        server.abort();
    }

    #[test]
    fn subscribe_without_a_configured_upstream_is_refused() {
        let registry = FeedRegistry::new(FrameFeedSettings::default());
        assert_eq!(
            registry.subscribe("cdp-1", &signing()).err(),
            Some(SubscribeError::Config(FeedError::UpstreamRequired))
        );
        assert_eq!(registry.counts(), FeedCounts::default());
    }

    /// The whole wired path: a device-style WS stream → console upstream feed → bounded hub →
    /// console viewer socket → a real WS client. The device crate cannot be a console test
    /// dependency, so the mock emits the exact envelope `ops_frames::FramePublisher` produces; that
    /// producer itself is pinned by its own device-side tests.
    #[tokio::test]
    async fn device_stream_reaches_a_ws_client_through_the_relay_without_a_malformed_gap() {
        use axum::extract::ws::WebSocketUpgrade;
        use axum::routing::get;
        use axum::Router;

        let tag = format!("e2e-{}", std::process::id());
        let device_tag = tag.clone();
        let device = Router::new()
            .route(
                "/ops/frames",
                get(move |upgrade: WebSocketUpgrade| {
                    let tag = device_tag.clone();
                    async move {
                        upgrade
                            .protocols([PROTOCOL])
                            .on_upgrade(move |mut socket| async move {
                                let _ = socket
                                    .send(Message::Text(device_frame(0, &tag).to_string()))
                                    .await;
                                // The exact ack that used to become `relay_rejected/frame_malformed`.
                                let _ = socket
                                    .send(Message::Text(
                                        json!({"applied": true, "control": "keyframe"}).to_string(),
                                    ))
                                    .await;
                                let _ = socket
                                    .send(Message::Text(device_frame(1, &tag).to_string()))
                                    .await;
                                let _ = socket.send(Message::Close(None)).await;
                            })
                    }
                }),
            )
            // The target list membership is checked against before the feed dials.
            .route(
                "/api/panel/browser",
                get(|| async { axum::Json(json!({ "targets": [{ "id": "t1" }] })) }),
            );
        let device_listener = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .expect("a loopback device stream");
        let device_port = device_listener.local_addr().unwrap().port();
        let device_server = tokio::spawn(async move { axum::serve(device_listener, device).await });

        // The registry is this test's own: the fixed upstream is the mock device, so no other
        // test's frames can reach this viewer and no process-global hub is involved.
        let registry = FeedRegistry::new(FrameFeedSettings::new(
            Some(format!("ws://127.0.0.1:{device_port}/ops/frames")),
            Some("device-token".to_owned()),
            None,
        ));
        let viewer_registry = registry.clone();
        let viewer = Router::new().route(
            "/ops/frames",
            get(move |upgrade: WebSocketUpgrade| {
                let registry = viewer_registry.clone();
                async move {
                    upgrade.protocols([PROTOCOL]).on_upgrade(move |socket| {
                        serve_viewer_socket(
                            socket,
                            Viewer::default(),
                            FrameParams {
                                target: Some("t1".to_owned()),
                                ..FrameParams::default()
                            },
                            registry,
                            signing(),
                        )
                    })
                }
            }),
        );
        let viewer_listener = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .expect("a loopback viewer socket");
        let viewer_port = viewer_listener.local_addr().unwrap().port();
        let viewer_server = tokio::spawn(async move { axum::serve(viewer_listener, viewer).await });

        let mut viewer_request = format!("ws://127.0.0.1:{viewer_port}/ops/frames")
            .as_str()
            .into_client_request()
            .unwrap();
        viewer_request
            .headers_mut()
            .insert("sec-websocket-protocol", PROTOCOL.parse().unwrap());
        let (mut client, _) = connect_async(viewer_request)
            .await
            .expect("the viewer upgrades");
        // Subscribe before the feed publishes, so neither frame can be missed.
        let hello = tokio::time::timeout(std::time::Duration::from_secs(2), client.next())
            .await
            .expect("a hello")
            .unwrap()
            .unwrap();
        let hello: Value = serde_json::from_str(hello.into_text().unwrap().as_str()).unwrap();
        assert_eq!(hello["hello"]["protocol"], PROTOCOL);
        // The viewer's target is echoed honestly in hello; the feed itself is the configured one.
        assert_eq!(hello["hello"]["target"], "t1");
        // The viewer's subscription is the only one, and it started the registry's device feed.
        assert_eq!(
            registry.counts(),
            FeedCounts {
                feeds: 1,
                viewers: 1
            }
        );

        let mut frames = Vec::new();
        let mut gaps = Vec::new();
        let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(4);
        while tokio::time::Instant::now() < deadline && frames.len() < 2 {
            let Some(Ok(event)) =
                tokio::time::timeout(std::time::Duration::from_secs(2), client.next())
                    .await
                    .expect("a relayed message within the bound")
            else {
                break;
            };
            let text = event.into_text().unwrap();
            let value: Value = serde_json::from_str(text.as_str()).unwrap();
            if value.get("gap").is_some() {
                gaps.push(value.clone());
            }
            // Only this test's tagged frames count; a gap is collected separately.
            if value["frame"]["frame_id"]
                .as_str()
                .is_some_and(|id| id.starts_with(&format!("{tag}:")))
            {
                frames.push(value);
            }
        }
        assert_eq!(
            frames.len(),
            2,
            "both device frames must reach the WS client"
        );
        assert_eq!(frames[0]["frame"]["frame_id"], format!("{tag}:0"));
        assert_eq!(frames[1]["frame"]["frame_id"], format!("{tag}:1"));
        assert!(
            gaps.iter()
                .all(|gap| gap["gap"]["reason"] != "relay_rejected"),
            "the control ack must not be rejected as frame_malformed: {gaps:?}"
        );
        device_server.abort();
        viewer_server.abort();
    }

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
    fn fixed_target_mode_refuses_a_different_target() {
        let fixed = FeedRegistry::new(FrameFeedSettings::new(
            Some("ws://127.0.0.1:7738/ops/frames?target=cdp-1".to_owned()),
            Some("server-token".to_owned()),
            None,
        ));
        assert_eq!(fixed.validate_request(None), Ok(Some("cdp-1".to_owned())));
        assert_eq!(
            fixed.validate_request(Some("cdp-1")),
            Ok(Some("cdp-1".to_owned()))
        );
        assert_eq!(
            fixed.validate_request(Some("cdp-2")),
            Err(TargetRefusal::Fixed)
        );
        assert_eq!(
            fixed.validate_request(Some("")),
            Err(TargetRefusal::Invalid)
        );
        let multi = FeedRegistry::new(FrameFeedSettings::new(
            Some("ws://127.0.0.1:7738/ops/frames".to_owned()),
            Some("server-token".to_owned()),
            None,
        ));
        assert_eq!(multi.validate_request(None), Ok(None));
        assert_eq!(
            multi.validate_request(Some("cdp-2")),
            Ok(Some("cdp-2".to_owned()))
        );
        assert_eq!(
            multi.validate_request(Some("a/b")),
            Err(TargetRefusal::Invalid)
        );
    }

    #[test]
    fn retry_delay_grows_and_caps() {
        let seconds: Vec<u64> = (0..8)
            .map(|attempt| retry_delay(attempt).as_secs())
            .collect();
        assert_eq!(seconds, vec![1, 2, 4, 8, 16, 30, 30, 30]);
    }

    #[tokio::test]
    async fn two_viewers_with_different_targets_receive_only_their_target() {
        let (port, witness, server) = mock_device(Vec::new()).await;
        let registry = registry_for(port);
        let mut first = registry.subscribe("t1", &signing()).expect("a t1 feed");
        let mut second = registry.subscribe("t2", &signing()).expect("a t2 feed");
        wait_for(
            || {
                let by_target = witness.by_target.lock().unwrap();
                by_target.get("t1") == Some(&1) && by_target.get("t2") == Some(&1)
            },
            "one device connection per target",
        )
        .await;
        assert_eq!(
            registry.counts(),
            FeedCounts {
                feeds: 2,
                viewers: 2
            }
        );
        first.feed().publish(device_frame(0, "only-t1"));
        second.feed().publish(device_frame(0, "only-t2"));
        assert_eq!(
            first.receiver.try_recv().expect("the t1 frame")["frame"]["frame_id"],
            "only-t1:0"
        );
        assert_eq!(
            second.receiver.try_recv().expect("the t2 frame")["frame"]["frame_id"],
            "only-t2:0"
        );
        assert!(
            first.receiver.try_recv().is_err(),
            "t1's viewer never receives t2's frame"
        );
        assert!(second.receiver.try_recv().is_err());
        assert_eq!(
            witness.connections.load(Ordering::SeqCst),
            2,
            "two targets are two device connections, never one shared"
        );
        drop(first);
        drop(second);
        server.abort();
    }

    #[tokio::test]
    async fn an_unbound_socket_gets_a_null_target_and_starts_no_feed() {
        let (port, witness, device_server) = mock_device(Vec::new()).await;
        let registry = registry_for(port);
        let (mut client, viewer_server) =
            viewer_client(registry.clone(), Viewer::default(), FrameParams::default()).await;
        let hello = next_json(&mut client).await;
        assert_eq!(hello["hello"]["target"], Value::Null);
        assert_eq!(hello["hello"]["gen"], Value::Null);
        assert_eq!(hello["hello"]["queued"], FEED_QUEUE_SLOTS);
        assert_eq!(registry.counts(), FeedCounts::default());
        assert_eq!(witness.connections.load(Ordering::SeqCst), 0);
        drop(client);
        viewer_server.abort();
        device_server.abort();
    }

    #[tokio::test]
    async fn e6_is_terminal_for_the_feed_and_closes_viewers() {
        let (port, witness, device_server) = mock_device(vec![e6_message()]).await;
        let registry = registry_for(port);
        let (mut client, viewer_server) = viewer_client(
            registry.clone(),
            Viewer::default(),
            FrameParams {
                target: Some("t1".to_owned()),
                ..FrameParams::default()
            },
        )
        .await;
        assert_eq!(next_json(&mut client).await["hello"]["target"], "t1");
        assert_eq!(next_json(&mut client).await["empty_state"]["key"], "E6");
        // The relay closes the viewer after E6, and the subscription goes with it.
        let closed = tokio::time::timeout(std::time::Duration::from_secs(2), client.next()).await;
        assert!(closed.is_ok(), "the viewer socket closes after E6");
        wait_for(
            || registry.counts() == FeedCounts::default(),
            "the feed to be removed",
        )
        .await;
        tokio::time::sleep(std::time::Duration::from_millis(1_200)).await;
        assert_eq!(
            witness.connections.load(Ordering::SeqCst),
            1,
            "E6 is terminal and never retried"
        );
        viewer_server.abort();
        device_server.abort();
    }

    #[tokio::test]
    async fn feed_and_viewer_limits_are_enforced() {
        let (port, _witness, server) = mock_device(Vec::new()).await;
        let registry = registry_for(port);
        let mut held = Vec::new();
        for index in 0..MAX_FEEDS {
            held.push(
                registry
                    .subscribe(&format!("t{index}"), &signing())
                    .expect("a feed"),
            );
        }
        assert_eq!(
            registry.counts(),
            FeedCounts {
                feeds: MAX_FEEDS,
                viewers: MAX_FEEDS
            }
        );
        assert_eq!(
            registry.subscribe("t-overflow", &signing()).err(),
            Some(SubscribeError::FeedLimit)
        );
        // One feed admits MAX_VIEWERS_PER_FEED viewers, no more.
        for _ in 1..MAX_VIEWERS_PER_FEED {
            held.push(registry.subscribe("t0", &signing()).expect("a viewer"));
        }
        assert_eq!(
            registry.subscribe("t0", &signing()).err(),
            Some(SubscribeError::ViewerLimit)
        );
        // The total cap refuses even a feed with room of its own.
        while registry.counts().viewers < MAX_VIEWERS_TOTAL {
            held.push(registry.subscribe("t2", &signing()).expect("a viewer"));
        }
        assert_eq!(
            registry.subscribe("t3", &signing()).err(),
            Some(SubscribeError::ViewerLimit)
        );
        assert_eq!(registry.counts().feeds, MAX_FEEDS);
        drop(held);
        assert_eq!(registry.counts(), FeedCounts::default());
        server.abort();
    }

    #[tokio::test]
    async fn a_terminal_feed_is_retired_and_a_new_binding_gets_e6_again() {
        let (port, witness, device_server) = mock_device(vec![e6_message()]).await;
        let registry = registry_for(port);
        let bind = || {
            viewer_client(
                registry.clone(),
                Viewer::default(),
                FrameParams {
                    target: Some("t1".to_owned()),
                    ..FrameParams::default()
                },
            )
        };
        let (mut first, first_server) = bind().await;
        assert_eq!(next_json(&mut first).await["hello"]["target"], "t1");
        assert_eq!(next_json(&mut first).await["empty_state"]["key"], "E6");
        let _ = tokio::time::timeout(std::time::Duration::from_secs(2), first.next()).await;
        // The entry is gone as soon as the task ends: it does not wait for the last viewer.
        wait_for(
            || registry.counts().feeds == 0,
            "the terminal feed to be retired",
        )
        .await;

        // A viewer binding after E6 must get the honest terminal state itself, never join the
        // task-less feed and wait in "connecting" forever.
        let (mut second, second_server) = bind().await;
        assert_eq!(next_json(&mut second).await["hello"]["target"], "t1");
        assert_eq!(
            next_json(&mut second).await["empty_state"]["key"],
            "E6",
            "a new binding re-asks the device instead of joining a dead feed"
        );
        assert_eq!(
            witness.connections.load(Ordering::SeqCst),
            2,
            "the terminal answer came from a fresh device connection"
        );
        first_server.abort();
        second_server.abort();
        device_server.abort();
    }

    #[tokio::test]
    async fn target_list_is_fetched_cached_and_bounded() {
        let targets: Vec<String> = (0..100).map(|index| format!("t{index}")).collect();
        let (port, witness, server) = mock_device_with_targets(Vec::new(), targets).await;
        let registry = registry_for(port);
        let first = registry.list_targets().await.expect("the device list");
        assert_eq!(first.len(), MAX_TARGETS_LISTED, "the message is bounded");
        assert_eq!(first[0].id, "t0");
        // Inside the TTL the answer is the cache: a picker poll is not a device call.
        let second = registry.list_targets().await.expect("the cached list");
        assert_eq!(first, second);
        assert_eq!(witness.list_requests.load(Ordering::SeqCst), 1);
        assert_eq!(
            *witness.list_tokens.lock().unwrap(),
            vec!["device-token".to_owned()],
            "the panel token is a header from configuration"
        );
        server.abort();
    }

    #[tokio::test]
    async fn target_list_is_byte_bounded_and_a_failure_is_not_cached() {
        // A failed read is not cached: the device coming back must be seen at once.
        let (port, witness, server) = mock_device_full(Vec::new(), ListBehavior::Status(503)).await;
        let registry = registry_for(port);
        assert_eq!(registry.list_targets().await, Err(TargetError::Device));
        assert_eq!(registry.list_targets().await, Err(TargetError::Device));
        assert_eq!(
            witness.list_requests.load(Ordering::SeqCst),
            2,
            "a failure is never cached"
        );
        server.abort();

        // An oversized body is cut while it streams in, not buffered to completion.
        let huge = format!(
            "{{\"targets\":[{}]}}",
            " ".repeat(MAX_TARGET_LIST_BYTES + 1)
        );
        let (port, _witness, server) = mock_device_full(Vec::new(), ListBehavior::Body(huge)).await;
        let registry = registry_for(port);
        assert_eq!(registry.list_targets().await, Err(TargetError::Device));
        server.abort();

        // Every cached string is bounded, not only the number of targets.
        let body = json!({ "targets": [{
            "id": "t1",
            "title": "x".repeat(MAX_TARGET_FIELD_CHARS + 100),
            "url": "https://example.test/".repeat(1_000),
        }] })
        .to_string();
        let (port, _witness, server) = mock_device_full(Vec::new(), ListBehavior::Body(body)).await;
        let registry = registry_for(port);
        let listed = registry.list_targets().await.expect("the device list");
        assert_eq!(listed[0].title.chars().count(), MAX_TARGET_FIELD_CHARS);
        assert_eq!(listed[0].url.chars().count(), MAX_TARGET_FIELD_CHARS);
        server.abort();
    }

    #[tokio::test]
    async fn the_target_cache_is_not_locked_across_the_device_read() {
        let (port, witness, server) = mock_device_full(
            Vec::new(),
            ListBehavior::SlowTargets(vec!["t1".to_owned()], std::time::Duration::from_millis(500)),
        )
        .await;
        let registry = registry_for(port);
        // Two viewers ask at once: one device read serves both, and neither blocks the cache.
        let first = tokio::spawn({
            let registry = registry.clone();
            async move { registry.list_targets().await }
        });
        let second = tokio::spawn({
            let registry = registry.clone();
            async move { registry.list_targets().await }
        });
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
        assert!(
            registry.target_cache.try_lock().is_ok(),
            "the cache mutex is free while the 2 s device read is in flight"
        );
        assert_eq!(
            witness.list_requests.load(Ordering::SeqCst),
            1,
            "the second caller waits for the first fetch instead of adding one"
        );
        assert_eq!(first.await.unwrap().expect("the list")[0].id, "t1");
        assert_eq!(second.await.unwrap().expect("the cached list")[0].id, "t1");
        assert_eq!(witness.list_requests.load(Ordering::SeqCst), 1);
        server.abort();
    }

    #[tokio::test]
    async fn target_list_message_is_redacted_per_viewer() {
        let (port, _witness, device_server) = mock_device(Vec::new()).await;
        let registry = registry_for(port);
        let full = Viewer {
            id: "full".to_owned(),
            grants: vec![Viewer::VIEW.to_owned()],
        };
        let (mut client, viewer_server) =
            viewer_client(registry.clone(), full, FrameParams::default()).await;
        assert_eq!(next_json(&mut client).await["hello"]["target"], Value::Null);
        client
            .send(UpstreamMessage::Text(
                json!({ "list_targets": true }).to_string(),
            ))
            .await
            .expect("the viewer asks for the list");
        let listed = next_json(&mut client).await;
        assert_eq!(listed["targets"]["available"][0]["id"], "t1");
        assert_eq!(listed["targets"]["available"][0]["title"], "Title t1");
        assert_eq!(listed["targets"]["current"], Value::Null);

        // A redacted viewer gets the ids alone: titles and urls are live page state.
        let (mut redacted, redacted_server) =
            viewer_client(registry, Viewer::default(), FrameParams::default()).await;
        assert!(next_json(&mut redacted).await["hello"]["redacted"]
            .as_bool()
            .unwrap());
        redacted
            .send(UpstreamMessage::Text(
                json!({ "list_targets": true }).to_string(),
            ))
            .await
            .expect("the redacted viewer asks for the list");
        let listed = next_json(&mut redacted).await;
        assert_eq!(listed["targets"]["available"][0]["id"], "t1");
        assert!(listed["targets"]["available"][0].get("title").is_none());
        assert!(listed["targets"]["available"][0].get("url").is_none());
        drop(client);
        drop(redacted);
        viewer_server.abort();
        redacted_server.abort();
        device_server.abort();
    }

    #[tokio::test]
    async fn target_not_in_the_device_list_is_refused_and_never_dialed() {
        // The mock device lists only t1.
        let (port, witness, device_server) = mock_device(Vec::new()).await;
        let registry = registry_for(port);
        let (mut client, viewer_server) = viewer_client(
            registry.clone(),
            Viewer::default(),
            FrameParams {
                target: Some("t2".to_owned()),
                ..FrameParams::default()
            },
        )
        .await;
        // No hello: the refusal comes before a subscription exists.
        assert_eq!(
            next_json(&mut client).await,
            json!({ "error": "target_not_allowed" })
        );
        assert_eq!(witness.connections.load(Ordering::SeqCst), 0);
        assert_eq!(registry.counts(), FeedCounts::default());
        drop(client);
        viewer_server.abort();
        device_server.abort();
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

    #[tokio::test]
    async fn entry_subscription_stream_reports_a_counted_lag_then_continues() {
        let registry = FeedRegistry::new(FrameFeedSettings::new(None, None, None));
        registry.install_test_feed("t1");
        let subscription = registry
            .subscribe("t1", &signing())
            .expect("a subscription");
        // Fill the ring past its capacity before anything reads: the loss is counted, not
        // silently skipped (the ring's exact size is tokio's, so only "some loss" is pinned).
        for _ in 0..20 {
            registry.publish_test("t1", json!({ "frame": { "frame_id": "dev:1:7" } }));
        }
        let mut stream = Box::pin(subscription.into_stream());
        let first = stream.next().await.expect("a chunk").expect("bytes");
        let gap: Value = serde_json::from_slice(&first).expect("the gap is JSON");
        assert!(
            gap["gap"]["count"].as_u64().is_some_and(|count| count >= 1),
            "the gap counts what was lost: {gap}"
        );
        assert_eq!(gap["gap"]["reason"], "relay_lag");
        let second = stream.next().await.expect("a chunk").expect("bytes");
        let message: Value = serde_json::from_slice(&second).expect("a message is JSON");
        assert_eq!(message["frame"]["frame_id"], "dev:1:7");
    }

    #[tokio::test]
    async fn entry_subscription_stream_ends_after_e6() {
        let registry = FeedRegistry::new(FrameFeedSettings::new(None, None, None));
        registry.install_test_feed("t1");
        let subscription = registry
            .subscribe("t1", &signing())
            .expect("a subscription");
        registry.publish_test("t1", json!({ "frame": { "frame_id": "dev:1:7" } }));
        registry.publish_test("t1", e6_message());
        let mut stream = Box::pin(subscription.into_stream());
        let first = stream.next().await.expect("a chunk").expect("bytes");
        let message: Value = serde_json::from_slice(&first).expect("a message is JSON");
        assert_eq!(message["frame"]["frame_id"], "dev:1:7");
        let second = stream.next().await.expect("a chunk").expect("bytes");
        let e6: Value = serde_json::from_slice(&second).expect("E6 is JSON");
        assert_eq!(e6, e6_message(), "E6 is relayed verbatim");
        assert!(
            stream.next().await.is_none(),
            "nothing follows the terminal E6"
        );
    }
}
