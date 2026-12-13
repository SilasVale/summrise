//! The frame relay hub: the feed registry, the bounded per-target feed queues viewers
//! subscribe to, subscriptions with their drop-unsubscribe accounting, and the cached
//! device target list. Extracted from `frames.rs`; the device feed loop lives in
//! `upstream_loop`, and the viewer socket and the route handler stay in `frames.rs` and
//! assemble this hub through `super::`.

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Instant;

use axum::body::Bytes;
use futures_util::stream::unfold;
use serde_json::{json, Value};
use tokio::sync::{broadcast, mpsc};
use tokio_tungstenite::tungstenite::Message as UpstreamMessage;

use super::super::super::AppState;
use super::{
    http_base, spawn_device_feed, target_url, valid_target, FeedConfig, FrameFeedSettings,
    GrantSigning, SubscribeError, TargetRefusal, FEED_QUEUE_SLOTS, MAX_FEEDS, MAX_TARGETS_LISTED,
    MAX_TARGET_FIELD_CHARS, MAX_TARGET_LIST_BYTES, MAX_VIEWERS_PER_FEED, MAX_VIEWERS_TOTAL,
    TARGET_LIST_TIMEOUT, TARGET_LIST_TTL, UPSTREAM_CONTROL_SLOTS,
};

/// The console's frame relay state, injected rather than process-global: one entry per target with
/// its device feed task, bounded hub and viewer count. Stage A is fixed-target, so every viewer
/// keys the same entry - exactly the one hub this replaces - but the state now belongs to an
/// instance, so a test can run its own without another test's frames reaching it.
pub(crate) struct FeedRegistry {
    settings: FrameFeedSettings,
    inner: Mutex<RegistryInner>,
    pub(super) target_cache: tokio::sync::Mutex<TargetCache>,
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
    pub(super) fn message(self) -> UpstreamMessage {
        match self {
            Self::Keyframe => UpstreamMessage::Text(json!({ "keyframe": true }).to_string()),
        }
    }
}

/// One target's frame feed: the bounded hub every viewer of that target subscribes to. The device
/// WebSocket task that publishes into it is owned by the registry entry and aborted with it.
pub(crate) struct Feed {
    pub(super) target: String,
    pub(super) hub: broadcast::Sender<Value>,
    pub(super) viewers: AtomicUsize,
    pub(super) control: mpsc::Sender<UpstreamControl>,
    /// Set before E6 is published. A viewer that subscribes concurrently either receives E6 on
    /// its own receiver or is rebound to a fresh feed; it can never join a task-less feed.
    pub(super) terminal: AtomicBool,
}

impl Feed {
    /// Publish one frame message. `0` receivers is a success with no subscribers, not a failure.
    pub(super) fn publish(&self, message: Value) -> usize {
        self.hub.send(message).unwrap_or(0)
    }

    pub(super) fn subscribe(&self) -> broadcast::Receiver<Value> {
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
    pub(super) fn to_json(&self, redacted: bool) -> Value {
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
pub(super) struct TargetCache {
    fetched: Option<Instant>,
    targets: Vec<TargetView>,
}

/// One viewer's hold on a feed. Dropping it is the whole unsubscribe path: the counts fall, and the
/// last viewer removes the feed and aborts its device task.
pub(crate) struct FeedSubscription {
    registry: Arc<FeedRegistry>,
    feed: Arc<Feed>,
    pub(super) receiver: broadcast::Receiver<Value>,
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
    pub(super) fn retire(&self, feed: &Arc<Feed>) {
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

#[cfg(test)]
mod tests {
    use super::super::tests::{message, signing, test_feed};
    use super::super::wire::e6_message;
    use super::super::{FeedError, FEED_BYTE_BUDGET, MESSAGE_CEILING_BYTES};
    use super::*;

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

    #[test]
    fn subscribe_without_a_configured_upstream_is_refused() {
        let registry = FeedRegistry::new(FrameFeedSettings::default());
        assert_eq!(
            registry.subscribe("cdp-1", &signing()).err(),
            Some(SubscribeError::Config(FeedError::UpstreamRequired))
        );
        assert_eq!(registry.counts(), FeedCounts::default());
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
}
