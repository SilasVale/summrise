//! The per-viewer merged journal feed behind `/events`.
//!
//! One viewer connection owns one [`FleetEventsSource`]: the coordinator writes the opening
//! `snapshot`, starts the in-process follow of the hub's own journal and one follow per online
//! node, merges their rows into the page's preserved frames (`device`, `reset`, keep-alive), and
//! keeps the composite per-device cursor. Every row is forwarded exactly once; a device's rows
//! arrive in sequence, a skipped range is announced as `reset` before the surviving row, and a
//! node failure never ends the page feed (its supervisor retries while the fleet lists it
//! online).
//!
//! A reconnect's cursor map opens each named device from `last delivered + 1`; a device the map
//! does not name opens from its bounded tail. The per-feed cap of the entry's relay is not the
//! events cap: each viewer has its own feed, and the process-wide [`crate::entry::stream::ViewerCaps`]
//! bounds tabs to 16.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;
use std::time::Duration;

use summrise_bus::{Bus, Envelope};
use tokio::sync::{mpsc, watch};
use tokio::task::JoinHandle;

use super::cursor::FleetCursor;
use super::frames;
use super::wire::{self, FollowReset};
use crate::entry::stream::StreamSource;

/// One viewer's verified identity facts at open. The local entry's viewer is [`EventViewer::local`].
#[derive(Clone, Debug)]
pub(crate) struct EventViewer {
    /// The browser assertion envelope JSON text (hub entry only): the credential a remote
    /// follow presents to its target. `None` on the local entry.
    pub(crate) assertion: Option<String>,
    /// The verified workspace hex (empty on the local entry).
    pub(crate) workspace: String,
    /// The verified principal role (the local entry is the one local operator).
    pub(crate) role: summrise_protocol::principal::Role,
}

impl EventViewer {
    /// The local entry's viewer: self scope, no assertion, no workspace claim.
    pub(crate) fn local() -> EventViewer {
        EventViewer {
            assertion: None,
            workspace: String::new(),
            role: summrise_protocol::principal::Role::Operator,
        }
    }

    /// The hub entry's viewer from its verified assertion cookie.
    pub(crate) fn hub(
        assertion: String,
        workspace: String,
        role: summrise_protocol::principal::Role,
    ) -> EventViewer {
        EventViewer {
            assertion: Some(assertion),
            workspace,
            role,
        }
    }
}

/// One device in a viewer's fleet.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct EventTarget {
    /// The device's node id (64 lowercase hex): the journal's subject and the dial target.
    pub(crate) device: String,
    /// Whether the fleet's presence lists the device online right now.
    pub(crate) online: bool,
    /// The hub's own device: followed from the in-process journal, never dialed.
    pub(crate) is_self: bool,
}

/// Why one follow could not be opened.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum FollowOpenError {
    /// A refusal that will not change while this feed lives (a target's pre-open refusal, a
    /// route that cannot be minted for this viewer): the feed does not retry it.
    Refused,
    /// A transport or handshake failure: the feed retries only while the fleet lists the target
    /// online.
    Unavailable,
}

/// One item a follow delivers to its supervisor.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum FollowItem {
    /// The lost range before the next row: the merge writes a `reset` frame first.
    Reset(FollowReset),
    /// One journal row, verbatim.
    Row(Envelope),
    /// One journal row replayed from the bounded tail a first open starts with (not a live row).
    /// The page still shows it as activity, but it is history, not a current task/call fact.
    Replay(Envelope),
    /// The follow is alive while its journal is quiet.
    Heartbeat,
    /// The follow ended cleanly; the supervisor reopens per its retry policy.
    End,
    /// The follow failed (transport error, protocol violation, oversized row): the supervisor
    /// reopens per its retry policy.
    Fail,
}

/// One opened follow: the supervisor pulls items from it and forwards them to the merge.
#[axum::async_trait]
pub(crate) trait EventStream: Send {
    /// The next item from this follow.
    async fn next(&mut self) -> FollowItem;
}

/// A fleet: who is in a viewer's fleet, and how to open one device's follow.
#[axum::async_trait]
pub(crate) trait EventFleet: Send + Sync {
    /// The devices this viewer's feed follows, in display order. The process's own device is
    /// always present with `is_self: true` and `online: true`.
    fn targets(&self, viewer: &EventViewer) -> Vec<EventTarget>;
    /// Open one target's follow from `from_seq` (0 = bounded tail).
    async fn open(
        &self,
        target: &EventTarget,
        viewer: &EventViewer,
        from_seq: u64,
    ) -> Result<Box<dyn EventStream>, FollowOpenError>;
}

/// The in-process follow of one device's journal (the hub's own, or the local entry's only
/// device): the same tail/replay/reset plan the node's `events.follow` runs.
pub(crate) struct LocalFollow {
    pending_reset: Option<FollowReset>,
    subscription: summrise_bus::Subscription,
    heartbeat: tokio::time::Interval,
    /// Last sequence replayed from the opening tail (0 when this follow starts live or from a
    /// cursor): those rows are history, never the page's current AI facts.
    replay_through: u64,
}

impl LocalFollow {
    /// Open a follow of `bus` from `from_seq`; `Err(Refused)` when the cursor is past the end.
    pub(crate) fn open(bus: &Bus, from_seq: u64) -> Result<LocalFollow, FollowOpenError> {
        let plan = wire::plan_follow(bus, from_seq).map_err(|_| FollowOpenError::Refused)?;
        let subscription = bus
            .subscribe(plan.start_seq)
            .map_err(|_| FollowOpenError::Unavailable)?;
        let mut heartbeat = tokio::time::interval_at(
            tokio::time::Instant::now() + wire::NODE_HEARTBEAT,
            wire::NODE_HEARTBEAT,
        );
        heartbeat.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        Ok(LocalFollow {
            pending_reset: plan.reset,
            subscription,
            heartbeat,
            replay_through: if from_seq == 0 { plan.last_seq } else { 0 },
        })
    }
}

#[axum::async_trait]
impl EventStream for LocalFollow {
    async fn next(&mut self) -> FollowItem {
        if let Some(reset) = self.pending_reset.take() {
            return FollowItem::Reset(reset);
        }
        tokio::select! {
            _ = self.heartbeat.tick() => FollowItem::Heartbeat,
            next = self.subscription.next() => match next {
                Some(envelope) if envelope.seq <= self.replay_through => FollowItem::Replay(envelope),
                Some(envelope) => FollowItem::Row(envelope),
                None => FollowItem::End,
            },
        }
    }
}

/// One item the merge task receives from a supervisor.
enum MergeMsg {
    /// The lost range for one device, before its next row or alone.
    Reset {
        /// The device whose journal reset.
        device: String,
        /// The lost range.
        reset: FollowReset,
    },
    /// One journal row for one device.
    Row {
        /// The device whose journal produced the row.
        device: String,
        /// The verbatim journal envelope.
        envelope: Envelope,
        /// True when the row is from the opening bounded tail (history, not a live fact).
        replay: bool,
    },
}

/// A supervisor task and the switch that cancels it.
struct Running {
    cancel: watch::Sender<bool>,
    handle: JoinHandle<()>,
}

impl Running {
    fn stop(self) {
        let _ = self.cancel.send(true);
        self.handle.abort();
    }
}

/// The merged SSE source for one viewer connection: a bounded chunk stream the entry's
/// `fanout` relays, with a coordinator task doing the fan-in behind it.
pub(crate) struct FleetEventsSource {
    rx: mpsc::Receiver<Arc<[u8]>>,
    cancel: watch::Sender<bool>,
    task: JoinHandle<()>,
}

impl Drop for FleetEventsSource {
    fn drop(&mut self) {
        let _ = self.cancel.send(true);
        self.task.abort();
    }
}

impl StreamSource for FleetEventsSource {
    async fn next_chunk(&mut self) -> Option<Result<Arc<[u8]>, ()>> {
        self.rx.recv().await.map(Ok)
    }
}

/// Spawn the merged source for one viewer from `cursor` (the parsed `Last-Event-ID`).
pub(crate) fn spawn_source(
    fleet: Arc<dyn EventFleet>,
    viewer: EventViewer,
    cursor: FleetCursor,
) -> FleetEventsSource {
    let (tx, rx) = mpsc::channel::<Arc<[u8]>>(64);
    let (cancel, _) = watch::channel(false);
    let task = tokio::spawn(run_coordinator(fleet, viewer, cursor, tx, cancel.clone()));
    FleetEventsSource { rx, cancel, task }
}

/// The coordinator: owns the cursor map, the expected next sequence per device, the fleet
/// refresh and its supervisors.
struct Coordinator {
    fleet: Arc<dyn EventFleet>,
    viewer: EventViewer,
    cursor: FleetCursor,
    /// The expected next sequence for each device whose position is known: seeded from the
    /// viewer's cursor at open and advanced by every delivered row / announced reset.
    next_seq: BTreeMap<String, u64>,
    running: BTreeMap<String, Running>,
    msg_tx: mpsc::Sender<MergeMsg>,
    frame_tx: mpsc::Sender<Arc<[u8]>>,
    cancel: watch::Sender<bool>,
    self_device: String,
}

impl Drop for Coordinator {
    fn drop(&mut self) {
        let _ = self.cancel.send(true);
        for (_, running) in std::mem::take(&mut self.running) {
            running.stop();
        }
    }
}

impl Coordinator {
    /// Start any online target not already running; stop any running target the fleet no longer
    /// lists online. Cursors and expected sequences are retained across an offline spell.
    fn reconcile(&mut self) {
        let targets = self.fleet.targets(&self.viewer);
        let mut wanted: BTreeSet<String> = BTreeSet::new();
        for target in targets.iter().filter(|target| target.online) {
            wanted.insert(target.device.clone());
            if !self.running.contains_key(&target.device) {
                let from_seq = self.cursor.open_seq_for(&target.device);
                if from_seq > 0 {
                    self.next_seq
                        .entry(target.device.clone())
                        .or_insert(from_seq);
                }
                let running = self.spawn_supervisor(target.clone(), from_seq);
                self.running.insert(target.device.clone(), running);
            }
        }
        // The in-process journal cannot go offline: once started, the self follow lives for the
        // whole feed even if a refresh omits it.
        if self.running.contains_key(&self.self_device) {
            wanted.insert(self.self_device.clone());
        }
        let dropped: Vec<String> = self
            .running
            .keys()
            .filter(|device| !wanted.contains(*device))
            .cloned()
            .collect();
        for device in dropped {
            if let Some(running) = self.running.remove(&device) {
                running.stop();
            }
        }
    }

    fn spawn_supervisor(&self, target: EventTarget, from_seq: u64) -> Running {
        let (cancel, cancel_rx) = watch::channel(false);
        let fleet = Arc::clone(&self.fleet);
        let viewer = self.viewer.clone();
        let tx = self.msg_tx.clone();
        let handle = tokio::spawn(run_supervisor(
            fleet, target, viewer, from_seq, tx, cancel_rx,
        ));
        Running { cancel, handle }
    }

    async fn run(mut self, mut msg_rx: mpsc::Receiver<MergeMsg>) {
        // The snapshot opens every connection, immediately and before any row.
        if self
            .frame_tx
            .send(Arc::from(frames::snapshot_frame()))
            .await
            .is_err()
        {
            return;
        }
        self.self_device = self
            .fleet
            .targets(&self.viewer)
            .into_iter()
            .find(|target| target.is_self)
            .map(|target| target.device)
            .unwrap_or_default();
        self.reconcile();

        let mut keepalive = tokio::time::interval(wire::FLEET_KEEPALIVE);
        keepalive.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        keepalive.tick().await;
        let mut refresh = tokio::time::interval(wire::FLEET_REFRESH);
        refresh.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        refresh.tick().await;

        loop {
            tokio::select! {
                msg = msg_rx.recv() => {
                    let Some(msg) = msg else { break; };
                    let frame = match msg {
                        MergeMsg::Reset { device, reset } => {
                            self.cursor.set(&device, reset.snapshot_seq);
                            self.next_seq
                                .insert(device.clone(), reset.snapshot_seq.saturating_add(1));
                            frames::reset_frame(&device, &reset, &self.cursor)
                        }
                        MergeMsg::Row { device, envelope, replay } => {
                            if let Some(expected) = self.next_seq.get(&device).copied() {
                                if envelope.seq < expected {
                                    // A row already delivered (a supervisor replays from
                                    // last+1, so this is only a race): never twice.
                                    continue;
                                }
                                if envelope.seq > expected {
                                    // A gap after earlier rows: announce the lost range before
                                    // the surviving row, never skip it silently.
                                    let reset = FollowReset {
                                        snapshot_seq: envelope.seq.saturating_sub(1),
                                        lost_from: expected,
                                        lost_to: envelope.seq.saturating_sub(1),
                                    };
                                    self.cursor.set(&device, reset.snapshot_seq);
                                    let frame = frames::reset_frame(&device, &reset, &self.cursor);
                                    if self.frame_tx.send(Arc::from(frame)).await.is_err() {
                                        break;
                                    }
                                }
                            }
                            self.cursor.set(&device, envelope.seq);
                            self.next_seq
                                .insert(device.clone(), envelope.seq.saturating_add(1));
                            frames::device_frame(&device, &envelope, &self.cursor, replay)
                        }
                    };
                    if self.frame_tx.send(Arc::from(frame)).await.is_err() {
                        break;
                    }
                }
                _ = keepalive.tick() => {
                    if self
                        .frame_tx
                        .send(Arc::from(frames::keepalive_frame()))
                        .await
                        .is_err()
                    {
                        break;
                    }
                }
                _ = refresh.tick() => {
                    self.reconcile();
                }
            }
        }
    }
}

async fn run_coordinator(
    fleet: Arc<dyn EventFleet>,
    viewer: EventViewer,
    cursor: FleetCursor,
    frame_tx: mpsc::Sender<Arc<[u8]>>,
    cancel: watch::Sender<bool>,
) {
    let (msg_tx, msg_rx) = mpsc::channel::<MergeMsg>(256);
    let coordinator = Coordinator {
        fleet,
        viewer,
        cursor,
        next_seq: BTreeMap::new(),
        running: BTreeMap::new(),
        msg_tx,
        frame_tx,
        cancel,
        self_device: String::new(),
    };
    coordinator.run(msg_rx).await;
}

/// Sleep unless the supervisor is cancelled; returns whether it was cancelled.
async fn sleep_or_cancel(duration: Duration, cancel: &mut watch::Receiver<bool>) -> bool {
    if *cancel.borrow() {
        return true;
    }
    tokio::select! {
        _ = tokio::time::sleep(duration) => *cancel.borrow(),
        changed = cancel.changed() => changed.is_err() || *cancel.borrow(),
    }
}

/// Whether the fleet still lists `target` online (the supervisor's retry gate).
fn still_online(fleet: &Arc<dyn EventFleet>, viewer: &EventViewer, target: &EventTarget) -> bool {
    fleet
        .targets(viewer)
        .into_iter()
        .any(|candidate| candidate.device == target.device && candidate.online)
}

/// One target's supervisor: opens the follow, forwards its resets/rows to the merge, and on a
/// transport failure or clean end retries only while the fleet still lists the target online.
///
/// A pre-open refusal ([`FollowOpenError::Refused`]) is permanent for this feed: no hot retry, no
/// repeated target audit pairs. The resume cursor is the last forwarded sequence + 1 (or the
/// reset's snapshot + 1), seeded from the open cursor when nothing was forwarded yet, so a
/// reconnect's replay is never widened to a fresh tail by a flaky first attempt.
async fn run_supervisor(
    fleet: Arc<dyn EventFleet>,
    target: EventTarget,
    viewer: EventViewer,
    initial_from: u64,
    tx: mpsc::Sender<MergeMsg>,
    mut cancel: watch::Receiver<bool>,
) {
    let mut resume_from = initial_from;
    let mut backoff = 0usize;
    loop {
        if *cancel.borrow() {
            return;
        }
        match fleet.open(&target, &viewer, resume_from).await {
            Ok(mut stream) => {
                backoff = 0;
                loop {
                    let item = tokio::select! {
                        _ = cancel.changed() => return,
                        item = stream.next() => item,
                    };
                    match item {
                        FollowItem::Reset(reset) => {
                            resume_from = reset.snapshot_seq.saturating_add(1);
                            let msg = MergeMsg::Reset {
                                device: target.device.clone(),
                                reset,
                            };
                            if tx.send(msg).await.is_err() {
                                return;
                            }
                        }
                        FollowItem::Row(envelope) => {
                            resume_from = envelope.seq.saturating_add(1);
                            let msg = MergeMsg::Row {
                                device: target.device.clone(),
                                replay: false,
                                envelope,
                            };
                            if tx.send(msg).await.is_err() {
                                return;
                            }
                        }
                        FollowItem::Replay(envelope) => {
                            resume_from = envelope.seq.saturating_add(1);
                            let msg = MergeMsg::Row {
                                device: target.device.clone(),
                                replay: true,
                                envelope,
                            };
                            if tx.send(msg).await.is_err() {
                                return;
                            }
                        }
                        FollowItem::Heartbeat => {}
                        // A clean end or a failure both mean the node is gone or replaced: the
                        // supervisor retries per the fleet's view, never surfacing an error.
                        FollowItem::End | FollowItem::Fail => break,
                    }
                }
            }
            Err(FollowOpenError::Refused) => return,
            Err(FollowOpenError::Unavailable) => {}
        }
        // Backoff first, then the fleet gate: retry only while listed online, and wait a full
        // refresh period between checks when it is offline.
        let wait = wire::RETRY_BACKOFF[backoff.min(wire::RETRY_BACKOFF.len() - 1)];
        backoff = (backoff + 1).min(wire::RETRY_BACKOFF.len() - 1);
        if sleep_or_cancel(wait, &mut cancel).await {
            return;
        }
        loop {
            if *cancel.borrow() {
                return;
            }
            if still_online(&fleet, &viewer, &target) {
                break;
            }
            if sleep_or_cancel(wire::FLEET_REFRESH, &mut cancel).await {
                return;
            }
        }
    }
}
