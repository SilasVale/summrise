//! Read-only observation (D10/D11): source-driven local SSE leases and the shared producer the
//! group `observe.follow` stream also runs on.
//!
//! Nothing here polls a source. A lease subscribes to the process journal (task, call, approval
//! and operator events), parks on the terminal output notifier, the browser screencast frame
//! notifier and the live-run change watch, and coalesces pushed signals to at most [`FPS`] frames
//! per second. Unchanged frames are omitted; a maintenance tick re-checks task/holder state and
//! keeps a browser screencast alive but never emits a frame.
//!
//! Strictly read-only: terminal screens are read without refreshing the idle clock, browser
//! observation only joins/starts a screencast of an already-live browser (never launches or opens a
//! page), and run observation only reads the boot-scoped live store. No input, resize, close,
//! approval decision, tool call or holder change exists on this path. Nothing is persisted or
//! replayed; a reconnect starts with a fresh `observe.ready`.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet, VecDeque};
use std::hash::{Hash, Hasher};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock, RwLock};
use std::time::{Duration, Instant};

use axum::body::{Body, Bytes};
use axum::http::{header, HeaderValue, StatusCode};
use axum::response::{IntoResponse, Response};
use base64::Engine as _;
use serde_json::{json, Value};
use summrise_bus::Envelope;
use summrise_core::{Holder, TaskId, TaskState};

use crate::capabilities::{browser, runs, terminal};
use crate::mcp::Audit;
use crate::operator::events::{self, EmittedRow};
use crate::operator::OperatorState;
use crate::txns::{Task, TxnRegistry};

pub(crate) mod group;

/// The latest router's observation dependencies. The group target's mesh hooks (`observe.follow`,
/// `observe.tasks`) and the shutdown path have no `AppState`; they use this process-level handle.
/// In production one device process builds one router.
static INSTALLED_DEPS: OnceLock<RwLock<Option<Arc<ObserveDeps>>>> = OnceLock::new();

/// Publish one router's observation dependencies for the process-level mesh/shutdown hooks.
pub(crate) fn install_deps(deps: Arc<ObserveDeps>) {
    *INSTALLED_DEPS
        .get_or_init(|| RwLock::new(None))
        .write()
        .unwrap_or_else(|poisoned| poisoned.into_inner()) = Some(deps);
}

/// Test-only override so group unit tests never race another test's router over the process
/// slot; production never sets it.
#[cfg(test)]
pub(crate) static TEST_DEPS: Mutex<Option<Arc<ObserveDeps>>> = Mutex::new(None);

/// The installed dependencies, when a router built them.
pub(crate) fn installed_deps() -> Option<Arc<ObserveDeps>> {
    #[cfg(test)]
    if let Some(deps) = TEST_DEPS
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .clone()
    {
        return Some(deps);
    }
    INSTALLED_DEPS
        .get_or_init(|| RwLock::new(None))
        .read()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .clone()
}

/// End every active observation lease with `server_stop` (called on graceful device shutdown).
pub(crate) fn shutdown_installed() {
    if let Some(deps) = installed_deps() {
        deps.hub.shutdown();
    }
}

/// Maximum observation frame rate per connection (coalescing of pushed source events, never a
/// screen-poll loop).
pub const FPS: u64 = 2;
/// Coalescing window that enforces [`FPS`].
pub(crate) const COALESCE_MS: u64 = 1000 / FPS;
/// Process-wide observation connections (local SSE + group follow leases).
pub const MAX_CONNECTIONS: usize = 8;
/// Observation connections per task.
pub const MAX_PER_TASK: usize = 4;
/// Observed sessions per connection.
pub const MAX_OBSERVED_SESSIONS: usize = 16;
/// Bounded per-connection event queue; the oldest event is dropped and `observe.lagged` reported.
pub const MAX_QUEUE: usize = 32;
/// Largest browser image frame (decoded bytes).
pub const MAX_IMAGE_BYTES: usize = 512 * 1024;
/// Largest browser image dimensions.
pub const MAX_IMAGE_WIDTH: u64 = 1920;
pub const MAX_IMAGE_HEIGHT: u64 = 1200;
/// Terminal screen text caps.
pub const TERMINAL_MAX_LINES: usize = 80;
pub const TERMINAL_MAX_BYTES: usize = 16 * 1024;
/// Run output tail cap.
pub const RUN_MAX_BYTES: usize = 16 * 1024;
/// How long a terminal watcher parks before re-checking liveness and the lease's stop flag.
const TERMINAL_PARK: Duration = Duration::from_secs(2);
/// Maintenance tick: re-checks task/holder state (no frame) and keeps the cast alive.
const MAINTENANCE: Duration = Duration::from_secs(20);
/// How many recent journal rows are scanned once at open to seed active calls and observed runs.
const SEED_SCAN: usize = 1024;

fn now_ms() -> i64 {
    crate::http::now_ms()
}

// ── Hub and lease caps ──────────────────────────────────────────────────────────────────────

/// Why a lease could not be opened.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum OpenError {
    /// The task id names no live or retained task on this device.
    TaskUnknown,
    /// The task already ended (completed/aborted/expired).
    TaskEnded,
    /// The task is handed over to the operator; observation is closed for it.
    TaskHandedOver,
    /// The session filter names no live observed session of this task (or a closed one).
    UnknownSession,
    /// A connection cap refused the lease (`observe_limit`).
    Limit,
    /// The audit row could not be written (no lease opened).
    AuditUnavailable,
}

struct HubInner {
    leases: Vec<(u64, Option<String>)>,
    next: u64,
}

/// The process-wide observation lease registry: 8 connections, 4 per task.
pub(crate) struct ObservationHub {
    inner: Mutex<HubInner>,
    shutdown: tokio::sync::watch::Sender<bool>,
}

impl ObservationHub {
    pub(crate) fn new() -> Self {
        Self {
            inner: Mutex::new(HubInner {
                leases: Vec::new(),
                next: 1,
            }),
            shutdown: tokio::sync::watch::channel(false).0,
        }
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, HubInner> {
        self.inner
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    /// Acquire one lease slot under the process-wide and per-task caps.
    pub(crate) fn try_acquire(
        self: &Arc<Self>,
        task_id: Option<&str>,
    ) -> Result<LeaseGuard, OpenError> {
        let mut inner = self.lock();
        if inner.leases.len() >= MAX_CONNECTIONS {
            return Err(OpenError::Limit);
        }
        if let Some(task) = task_id {
            let per_task = inner
                .leases
                .iter()
                .filter(|(_, held)| held.as_deref() == Some(task))
                .count();
            if per_task >= MAX_PER_TASK {
                return Err(OpenError::Limit);
            }
        }
        let id = inner.next;
        inner.next = inner.next.saturating_add(1);
        inner.leases.push((id, task_id.map(str::to_owned)));
        Ok(LeaseGuard {
            hub: Arc::clone(self),
            id,
        })
    }

    /// End every active lease (`observe.end` reason `server_stop`) on device shutdown.
    pub(crate) fn shutdown(&self) {
        let _ = self.shutdown.send(true);
    }

    pub(crate) fn subscribe_shutdown(&self) -> tokio::sync::watch::Receiver<bool> {
        self.shutdown.subscribe()
    }
}

/// A held observation lease slot; dropping it releases the slot.
pub(crate) struct LeaseGuard {
    hub: Arc<ObservationHub>,
    id: u64,
}

impl Drop for LeaseGuard {
    fn drop(&mut self) {
        let mut inner = self.hub.lock();
        inner.leases.retain(|(id, _)| *id != self.id);
    }
}

// ── Bounded queue with drop-oldest + observe.lagged ─────────────────────────────────────────

struct QItem {
    event: String,
    data: Value,
}

struct QueueInner {
    items: VecDeque<QItem>,
    task_id: Option<String>,
}

/// The bounded per-connection event queue. The SSE body (or the group frame pump) drains it; the
/// producer pushes events. When full, the oldest event is dropped and an `observe.lagged` event
/// carrying the dropped count is inserted (coalescing into an adjacent lagged event).
pub(crate) struct EventQueue {
    inner: Mutex<QueueInner>,
    notify: tokio::sync::Notify,
    closed: tokio::sync::watch::Sender<bool>,
}

impl EventQueue {
    pub(crate) fn new(task_id: Option<&str>) -> Arc<Self> {
        Arc::new(Self {
            inner: Mutex::new(QueueInner {
                items: VecDeque::new(),
                task_id: task_id.map(str::to_owned),
            }),
            notify: tokio::sync::Notify::new(),
            closed: tokio::sync::watch::channel(false).0,
        })
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, QueueInner> {
        self.inner
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    fn lagged_data(&self, dropped: u64, reason: Option<&str>) -> Value {
        let task_id = self.lock().task_id.clone();
        let mut data = json!({ "dropped": dropped, "task_id": task_id });
        if let Some(reason) = reason {
            data["reason"] = json!(reason);
        }
        data
    }

    /// Push one event. Full queue ⇒ drop oldest + `observe.lagged`. Returns `false` when the
    /// connection is already closed.
    pub(crate) fn push_event(&self, event: &str, data: Value) -> bool {
        let mut q = self.lock();
        if *self.closed.borrow() {
            return false;
        }
        let mut dropped = 0u64;
        // Leave room for the lagged event and the new event.
        while q.items.len() + 2 > MAX_QUEUE {
            match q.items.pop_front() {
                Some(old) if old.event == "observe.lagged" => {
                    if let Some(count) = old.data.get("dropped").and_then(Value::as_u64) {
                        dropped = dropped.saturating_add(count);
                    }
                }
                Some(_) => dropped += 1,
                None => break,
            }
        }
        if dropped > 0 {
            // Build the lagged event from the already-held queue state (never re-lock `inner`
            // while it is held: that would self-deadlock).
            let task_id = q.task_id.clone();
            q.items.push_back(QItem {
                event: "observe.lagged".to_owned(),
                data: json!({ "dropped": dropped, "task_id": task_id }),
            });
        }
        q.items.push_back(QItem {
            event: event.to_owned(),
            data,
        });
        drop(q);
        self.notify.notify_one();
        true
    }

    /// Report `dropped` events that were not delivered (oversize image, oversized dimensions).
    pub(crate) fn push_lagged(&self, dropped: u64, reason: &str) {
        let data = self.lagged_data(dropped, Some(reason));
        let _ = self.push_event("observe.lagged", data);
    }

    fn pop(&self) -> Option<Bytes> {
        let item = self.lock().items.pop_front()?;
        Some(sse_bytes(&item.event, &item.data))
    }

    /// Pop one raw `(event, data)` pair for the group target's `Kind::Stream` pump.
    pub(crate) fn pop_item(&self) -> Option<(String, Value)> {
        let item = self.lock().items.pop_front()?;
        Some((item.event, item.data))
    }

    /// Wait until an item is queued or the connection closes.
    pub(crate) async fn wait(&self) {
        loop {
            if !self.lock().items.is_empty() || *self.closed.borrow() {
                return;
            }
            let mut closed = self.closed.subscribe();
            if *closed.borrow() {
                return;
            }
            tokio::select! {
                _ = self.notify.notified() => {}
                _ = closed.changed() => {}
            }
        }
    }

    /// Close the queue: the SSE body drains what is queued and ends.
    pub(crate) fn close(&self) {
        let _ = self.closed.send(true);
        self.notify.notify_waiters();
    }

    pub(crate) fn is_closed(&self) -> bool {
        *self.closed.borrow()
    }

    /// Park until the connection closes (page closed, group subscriber closed).
    pub(crate) async fn wait_closed(&self) {
        let mut rx = self.closed.subscribe();
        while !*rx.borrow() {
            if rx.changed().await.is_err() {
                return;
            }
        }
    }
}

/// Render one named SSE event (`event: <name>\ndata: <json>\n\n`).
pub(crate) fn sse_bytes(event: &str, data: &Value) -> Bytes {
    let mut out = String::with_capacity(64 + event.len());
    out.push_str("event: ");
    out.push_str(event);
    out.push('\n');
    out.push_str("data: ");
    out.push_str(&serde_json::to_string(data).unwrap_or_else(|_| "{}".to_owned()));
    out.push_str("\n\n");
    Bytes::from(out)
}

/// The SSE body for one local observation lease. Dropping the body closes the queue; the producer
/// sees the close, ends, writes one `observe.stopped` audit row and releases the lease slot.
pub(crate) fn sse_response(queue: Arc<EventQueue>) -> Response {
    struct LeaseStream {
        queue: Arc<EventQueue>,
        wait: Option<std::pin::Pin<Box<dyn std::future::Future<Output = ()> + Send>>>,
    }
    impl Drop for LeaseStream {
        fn drop(&mut self) {
            // The page closed the connection: the producer ends, audits `observe.stopped` and
            // releases the lease slot.
            self.queue.close();
        }
    }
    impl futures_util::Stream for LeaseStream {
        type Item = Result<Bytes, std::convert::Infallible>;

        fn poll_next(
            self: std::pin::Pin<&mut Self>,
            cx: &mut std::task::Context<'_>,
        ) -> std::task::Poll<Option<Self::Item>> {
            let this = self.get_mut();
            loop {
                if let Some(bytes) = this.queue.pop() {
                    return std::task::Poll::Ready(Some(Ok(bytes)));
                }
                if this.queue.is_closed() {
                    return std::task::Poll::Ready(None);
                }
                if this.wait.is_none() {
                    let queue = Arc::clone(&this.queue);
                    // A 10 s keep-alive comment lets a dead page socket be noticed and keeps a
                    // quiet stream from looking idle to an intermediary. It is never an event and
                    // never produces a frame.
                    this.wait = Some(Box::pin(async move {
                        let _ = tokio::time::timeout(Duration::from_secs(10), queue.wait()).await;
                    }));
                }
                let ready = match this.wait.as_mut() {
                    Some(future) => future.as_mut().poll(cx).is_ready(),
                    None => false,
                };
                if ready {
                    this.wait = None;
                    if let Some(bytes) = this.queue.pop() {
                        return std::task::Poll::Ready(Some(Ok(bytes)));
                    }
                    if this.queue.is_closed() {
                        return std::task::Poll::Ready(None);
                    }
                    return std::task::Poll::Ready(Some(Ok(Bytes::from_static(
                        b": keep-alive\n\n",
                    ))));
                }
                return std::task::Poll::Pending;
            }
        }
    }
    let body = Body::from_stream(LeaseStream { queue, wait: None });
    let mut response = Response::new(body);
    *response.status_mut() = StatusCode::OK;
    let headers = response.headers_mut();
    headers.insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("text/event-stream"),
    );
    headers.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    headers.insert("x-accel-buffering", HeaderValue::from_static("no"));
    response
}

// ── Dependencies and shared observation state ───────────────────────────────────────────────

/// Everything a producer reads: the process's own registries and journal (never a copy).
#[derive(Clone)]
pub(crate) struct ObserveDeps {
    pub(crate) device_id: String,
    pub(crate) audit: Arc<Audit>,
    pub(crate) bus: Option<Arc<summrise_bus::Bus>>,
    pub(crate) txns: Arc<TxnRegistry>,
    pub(crate) terminal: Arc<terminal::PtyRegistry>,
    pub(crate) browser: Arc<browser::BrowserRegistry>,
    pub(crate) operator: Arc<OperatorState>,
    pub(crate) runs: Arc<runs::Runs>,
    pub(crate) hub: Arc<ObservationHub>,
}

/// One task session the producer observes: a terminal screen, a browser page target or a run.
#[derive(Clone, Debug)]
pub(crate) struct ObservedSession {
    /// The session id the ready snapshot and every frame carry (`session-N`, `browser:<id>`,
    /// `run:<id>`).
    id: String,
    /// `terminal` | `browser` | `run`.
    kind: &'static str,
    tool: String,
    target: Option<String>,
    terminal_id: Option<terminal::SessionId>,
}

#[derive(Clone, Debug, Default)]
struct ActiveCall {
    trace: Option<String>,
    tool: Option<String>,
    client: Option<String>,
}

#[derive(Default)]
struct SignalState {
    active_calls: HashMap<String, ActiveCall>,
    pending_approvals: HashMap<String, Value>,
    seq: HashMap<String, u64>,
    last_sig: HashMap<String, String>,
    sessions: BTreeMap<String, ObservedSession>,
    /// Last emitted remote task summary signature per task (group discovery only).
    task_sig: HashMap<String, u64>,
    /// Browser observation handles by target.
    casts: HashMap<String, Arc<browser::CastObservation>>,
    /// First-frame screenshots for browser sessions, keyed by target.
    first_frames: HashMap<String, Value>,
    /// Watcher handles by observed session id (aborted when the session ends/lease ends).
    watchers: HashMap<String, tokio::task::JoinHandle<()>>,
    paused: bool,
    holder: Option<Holder>,
}

// ── Session discovery ───────────────────────────────────────────────────────────────────────

/// A run id discovered from the task's journal (`call.finished` with `runs.exec` + `run_id`).
fn discover_runs(deps: &ObserveDeps, task_id: &TaskId) -> Vec<String> {
    let Some(bus) = deps.bus.as_ref() else {
        return Vec::new();
    };
    let Ok(rows) = bus.scan_newest(SEED_SCAN) else {
        return Vec::new();
    };
    let mut seen = HashSet::new();
    let mut runs = Vec::new();
    for row in rows {
        if row.kind != "call.finished" {
            continue;
        }
        let payload = &row.payload;
        if payload.get("tool").and_then(Value::as_str) != Some("runs.exec") {
            continue;
        }
        if payload.get("task_id").and_then(Value::as_str) != Some(task_id.as_str()) {
            continue;
        }
        let Some(run_id) = payload.get("run_id").and_then(Value::as_str) else {
            continue;
        };
        if run_id.is_empty() || !seen.insert(run_id.to_owned()) {
            continue;
        }
        runs.push(run_id.to_owned());
    }
    // Keep the newest few runs so terminals/browsers keep room under the session cap.
    runs.truncate(MAX_OBSERVED_SESSIONS / 2);
    runs.reverse();
    runs
}

/// Collect the live observed sessions of `task`: open terminal/browser task sessions plus runs the
/// journal attributes to the task. Never includes Files/Screen.
fn collect_sessions(deps: &ObserveDeps, task: &Task) -> Vec<ObservedSession> {
    let mut out: Vec<ObservedSession> = Vec::new();
    for session in task.sessions.values() {
        if session.state != "open" {
            continue;
        }
        match session.kind {
            "terminal" => {
                let Some(sid) = terminal::SessionId::parse(&session.id) else {
                    continue;
                };
                if !deps.terminal.observe_alive(&sid) {
                    continue;
                }
                out.push(ObservedSession {
                    id: session.id.clone(),
                    kind: "terminal",
                    tool: session.tool.clone(),
                    target: None,
                    terminal_id: Some(sid),
                });
            }
            "browser" => {
                let Some(target) = session.id.strip_prefix("browser:") else {
                    continue;
                };
                out.push(ObservedSession {
                    id: session.id.clone(),
                    kind: "browser",
                    tool: session.tool.clone(),
                    target: Some(target.to_owned()),
                    terminal_id: None,
                });
            }
            "run" => {
                let run_id = session
                    .id
                    .strip_prefix("run:")
                    .unwrap_or(session.id.as_str())
                    .to_owned();
                out.push(ObservedSession {
                    id: format!("run:{run_id}"),
                    kind: "run",
                    tool: session.tool.clone(),
                    target: Some(run_id),
                    terminal_id: None,
                });
            }
            _ => {}
        }
    }
    let known: HashSet<String> = out.iter().map(|session| session.id.clone()).collect();
    for run_id in discover_runs(deps, &task.id) {
        let id = format!("run:{run_id}");
        if known.contains(&id) {
            continue;
        }
        if deps.runs.observe_run(&run_id, 1).is_none() {
            continue;
        }
        out.push(ObservedSession {
            id,
            kind: "run",
            tool: "runs.exec".to_owned(),
            target: Some(run_id),
            terminal_id: None,
        });
    }
    out.truncate(MAX_OBSERVED_SESSIONS);
    out
}

fn session_kind_rank(session: &ObservedSession) -> u8 {
    match session.kind {
        "terminal" => 0,
        "browser" => 1,
        _ => 2,
    }
}

fn task_client_name(task: &Task) -> Option<String> {
    task.client.as_ref().map(|client| client.name.clone())
}

fn session_call<'a>(state: &'a SignalState, session_id: &str) -> Option<&'a ActiveCall> {
    state.active_calls.get(session_id)
}

fn session_state(state: &SignalState, session: &ObservedSession) -> String {
    let Some(call) = session_call(state, &session.id) else {
        return "idle".to_owned();
    };
    let waiting = call.trace.as_ref().is_some_and(|trace| {
        state.pending_approvals.get(trace).is_some_and(|approval| {
            approval.get("state").and_then(Value::as_str) == Some("pending")
        })
    });
    if waiting {
        "waiting_approval".to_owned()
    } else {
        "running".to_owned()
    }
}

fn session_ready_json(state: &SignalState, task: &Task, session: &ObservedSession) -> Value {
    let call = session_call(state, &session.id);
    json!({
        "session_id": session.id,
        "kind": session.kind,
        "tool": call.and_then(|call| call.tool.clone()).unwrap_or_else(|| session.tool.clone()),
        "call": call.and_then(|call| call.trace.clone()),
        "client": call.and_then(|call| call.client.clone()).or_else(|| task_client_name(task)),
        "state": session_state(state, session),
    })
}

// ── Producer ────────────────────────────────────────────────────────────────────────────────

/// One observation lease's producer inputs.
pub(crate) struct LeaseSpec {
    /// `local` or `group` (audit scope and event `source`).
    pub(crate) scope: &'static str,
    /// `local` or `group` (`observe.ready.source`).
    pub(crate) source: &'static str,
    /// The observed task; `None` is the group discovery-only stream (read-only task summaries).
    pub(crate) task_id: Option<TaskId>,
    /// Optional session filter; only valid with a task.
    pub(crate) session: Option<String>,
    /// The peer device id for a group lease (audit only; never a secret).
    pub(crate) peer: Option<String>,
}

enum Signal {
    Bus(Envelope),
    Terminal(String),
    Browser(String),
    SessionGone(String),
    Runs,
}

/// Decide whether the observed task still admits observation; `Some(reason)` ends the lease.
fn task_end_reason(
    deps: &ObserveDeps,
    task_id: &TaskId,
    initial_holder: &Holder,
) -> Option<&'static str> {
    let Some(task) = deps.txns.task(task_id) else {
        return Some("task_removed");
    };
    match task.state {
        TaskState::Running => {}
        TaskState::HandedOver => return Some("handed_over"),
        TaskState::Expired => return Some("task_expired"),
        TaskState::Completed | TaskState::Aborted => return Some("task_ended"),
    }
    if task.effective_holder() != initial_holder {
        return Some("holder_changed");
    }
    None
}

/// The task must be open (running) before a lease opens; returns its end reason otherwise.
fn open_gate(deps: &ObserveDeps, task_id: &TaskId) -> Result<Task, OpenError> {
    let Some(task) = deps.txns.task(task_id) else {
        return Err(OpenError::TaskUnknown);
    };
    match task.state {
        TaskState::Running => Ok(task),
        TaskState::HandedOver => Err(OpenError::TaskHandedOver),
        TaskState::Expired | TaskState::Completed | TaskState::Aborted => Err(OpenError::TaskEnded),
    }
}

/// Validate one local observation open: task gate, session filter, session cap. Answers the task
/// and the observed sessions (empty for the group discovery-only stream).
pub(crate) fn prepare_local(
    deps: &ObserveDeps,
    task_id: &TaskId,
    session: Option<&str>,
) -> Result<(Task, Vec<ObservedSession>), OpenError> {
    let task = open_gate(deps, task_id)?;
    let mut sessions = collect_sessions(deps, &task);
    if let Some(filter) = session {
        let Some(found) = sessions.into_iter().find(|entry| entry.id == filter) else {
            return Err(OpenError::UnknownSession);
        };
        sessions = vec![found];
    }
    sessions.sort_by_key(session_kind_rank);
    sessions.truncate(MAX_OBSERVED_SESSIONS);
    Ok((task, sessions))
}

/// Open one lease: acquire a hub slot, create its bounded queue, write the `observe.started` audit
/// row, and spawn the source-driven producer (which owns the slot for its whole life).
pub(crate) async fn open_lease(
    deps: &ObserveDeps,
    spec: LeaseSpec,
    sessions: Vec<ObservedSession>,
    task_snapshot: Option<Task>,
) -> Result<Arc<EventQueue>, OpenError> {
    let guard = deps
        .hub
        .try_acquire(spec.task_id.as_ref().map(|id| id.as_str()))?;
    let queue = EventQueue::new(spec.task_id.as_ref().map(|id| id.as_str()));
    let started = EmittedRow::new(
        "observe.started",
        spec.scope,
        &deps.device_id,
        json!({
            "task_id": spec.task_id.as_ref().map(|id| id.as_str()),
            "session": spec.session,
            "source": spec.source,
            "peer": spec.peer,
            "remote": spec.scope == "group",
            "at_ms": now_ms(),
        }),
    );
    if !events::emit(deps.audit.as_ref(), deps.bus.as_deref(), started, now_ms()).await {
        return Err(OpenError::AuditUnavailable);
    }
    let producer = Producer {
        deps: deps.clone(),
        spec,
        queue: Arc::clone(&queue),
        _guard: guard,
        started_at: Instant::now(),
        frames_sent: 0,
        lagged_total: 0,
        state: SignalState::default(),
        sessions,
        task_snapshot,
        stopped: Arc::new(AtomicBool::new(false)),
    };
    tokio::spawn(producer.run());
    Ok(queue)
}

/// The signature of one frame: the body signature plus the metadata the page renders beside it.
/// A call starting or finishing (or an approval state change) changes state/tool/call/client even
/// when the body is unchanged, and the page still needs that transition.
fn frame_signature(
    body_sig: &str,
    state: &str,
    tool: &str,
    call: Option<&str>,
    client: Option<&str>,
) -> String {
    format!(
        "{body_sig}\u{1f}{state}\u{1f}{tool}\u{1f}{}\u{1f}{}",
        call.unwrap_or(""),
        client.unwrap_or("")
    )
}

/// The source-driven producer for one observation lease.
struct Producer {
    deps: ObserveDeps,
    spec: LeaseSpec,
    queue: Arc<EventQueue>,
    /// Held for the producer's whole life: the lease slot is released when the producer ends.
    _guard: LeaseGuard,
    started_at: Instant,
    frames_sent: u64,
    lagged_total: u64,
    state: SignalState,
    sessions: Vec<ObservedSession>,
    task_snapshot: Option<Task>,
    stopped: Arc<AtomicBool>,
}

impl Producer {
    async fn run(mut self) {
        let end_reason: &'static str;
        let task_id = self.spec.task_id.clone();
        let mut shutdown = self.deps.hub.subscribe_shutdown();
        let (sig_tx, mut sig_rx) = tokio::sync::mpsc::unbounded_channel::<Signal>();

        // Seed active calls and pending approvals from the bounded journal tail so a reconnect's
        // snapshot carries the server truth (never a client copy).
        let mut cursor = 0u64;
        if let Some(bus) = self.deps.bus.as_ref() {
            cursor = bus.last_seq().saturating_add(1);
            if let Ok(rows) = bus.scan_newest(SEED_SCAN) {
                for row in rows.into_iter().rev() {
                    self.seed_event(&row);
                }
            }
        }
        let mut bus_handle: Option<tokio::task::JoinHandle<()>> = None;
        if let Some(bus) = self.deps.bus.clone() {
            if let Ok(mut sub) = bus.subscribe(cursor) {
                let tx = sig_tx.clone();
                bus_handle = Some(tokio::spawn(async move {
                    while let Some(envelope) = sub.next().await {
                        let _ = tx.send(Signal::Bus(envelope));
                    }
                }));
            }
        }

        // Register the observed sessions.
        let initial_holder = self
            .task_snapshot
            .as_ref()
            .map(|task| task.effective_holder().clone());
        if let Some(task) = self.task_snapshot.clone() {
            self.state.holder = Some(task.effective_holder().clone());
            self.state.paused = task.paused;
            for session in &self.sessions {
                self.state
                    .sessions
                    .insert(session.id.clone(), session.clone());
            }
            self.spawn_watchers(&task, &sig_tx).await;
        }

        // Initial snapshot: one `observe.ready` (fresh on every open/reconnect).
        self.emit_ready().await;
        if let Some(task) = self.task_snapshot.clone() {
            self.emit_pending_approvals(&task);
        }
        if self.spec.task_id.is_none() {
            self.emit_task_discovery(true);
        }
        // First frames: terminal screens and run tails are emitted on the first coalesced tick;
        // browser first frames come from the cast or a one-shot existing-page screenshot.

        let mut dirty: BTreeSet<String> = BTreeSet::new();
        // The initial tick renders the first frame of every observed session.
        for session in &self.sessions {
            dirty.insert(session.id.clone());
        }
        let mut task_dirty = self.spec.task_id.is_none();
        // The initial tick renders the first frame of every observed session (source truth at
        // open); later ticks are scheduled only from pushed source signals.
        let mut next_emit: Option<tokio::time::Instant> = Some(tokio::time::Instant::now());
        let mut last_emit: Option<Instant> = None;
        let mut maintenance = tokio::time::interval(MAINTENANCE);
        maintenance.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        maintenance.tick().await; // consume the immediate tick

        loop {
            if self.queue.is_closed() {
                end_reason = if self.spec.scope == "local" {
                    "page_closed"
                } else {
                    "subscriber_closed"
                };
                break;
            }
            if *shutdown.borrow() {
                end_reason = "server_stop";
                break;
            }
            let sleep = async {
                match next_emit {
                    Some(at) => tokio::time::sleep_until(at).await,
                    None => std::future::pending::<()>().await,
                }
            };
            tokio::select! {
                biased;
                _ = self.queue.wait_closed() => {
                    end_reason = if self.spec.scope == "local" { "page_closed" } else { "subscriber_closed" };
                    break;
                }
                _ = shutdown.changed() => {
                    if *shutdown.borrow() {
                        end_reason = "server_stop";
                        break;
                    }
                }
                _ = maintenance.tick() => {
                    // Maintenance only: refresh browser casts and re-check state. Never a frame by itself.
                    self.maintain(&sig_tx).await;
                    if let Some(tid) = &task_id {
                        if let Some(holder) = &initial_holder {
                            if let Some(reason) = task_end_reason(&self.deps, tid, holder) {
                                end_reason = reason;
                                break;
                            }
                        }
                    }
                    if self.spec.task_id.is_none() {
                        task_dirty = true;
                    }
                }
                signal = sig_rx.recv() => {
                    match signal {
                        None => {
                            end_reason = "server_stop";
                            break;
                        }
                        Some(Signal::Bus(envelope)) => {
                            if let Some(reason) = self.apply_bus(&envelope, &mut dirty, &mut task_dirty) {
                                end_reason = reason;
                                break;
                            }
                            // A `task.session` open adds the session now; wire its watcher now
                            // rather than waiting up to 20 s for the next maintenance tick.
                            if self.spec.task_id.is_some() {
                                self.attach_missing_watchers(&sig_tx).await;
                            }
                        }
                        Some(Signal::Terminal(id)) => {
                            dirty.insert(id);
                        }
                        Some(Signal::Browser(target)) => {
                            if let Some(id) = self.session_id_for_target(&target) {
                                dirty.insert(id);
                            }
                        }
                        Some(Signal::Runs) => {
                            self.refresh_runs(&sig_tx, &mut dirty);
                        }
                        Some(Signal::SessionGone(id)) => {
                            self.end_session(&id, "closed");
                            if self.spec.session.as_deref() == Some(id.as_str()) {
                                end_reason = "session_end";
                                break;
                            }
                            dirty.remove(&id);
                        }
                    }
                }
                _ = sleep, if next_emit.is_some() => {
                    if self.emit_dirty(&mut dirty, &mut task_dirty).await {
                        last_emit = Some(Instant::now());
                    }
                }
            }
            if self.queue.is_closed() {
                end_reason = if self.spec.scope == "local" {
                    "page_closed"
                } else {
                    "subscriber_closed"
                };
                break;
            }
            // Re-check the task state after every wake so a handover or end the journal did not
            // carry (or a racing change) still ends the lease.
            if let (Some(tid), Some(holder)) = (&task_id, &initial_holder) {
                if let Some(reason) = task_end_reason(&self.deps, tid, holder) {
                    end_reason = reason;
                    break;
                }
            }
            if !dirty.is_empty() || task_dirty {
                let earliest = match last_emit {
                    Some(last) => last + Duration::from_millis(COALESCE_MS),
                    None => Instant::now(),
                };
                let at = if Instant::now() >= earliest {
                    Instant::now()
                } else {
                    earliest
                };
                next_emit = Some(tokio::time::Instant::from_std(at));
            } else {
                next_emit = None;
            }
        }

        // Terminal path: one `observe.end` (unless the subscriber is already gone) then one
        // `observe.stopped` audit row. Order: end frame first, then audit, then close.
        if !self.queue.is_closed() {
            self.queue.push_event(
                "observe.end",
                json!({
                    "reason": end_reason,
                    "task_id": self.spec.task_id.as_ref().map(|id| id.as_str()),
                }),
            );
        }
        self.write_stopped(end_reason).await;
        self.queue.close();
        self.stop_watchers();
        self.release_casts().await;
        self.stopped.store(true, Ordering::SeqCst);
        if let Some(handle) = bus_handle {
            handle.abort();
        }
        drop(sig_tx);
    }

    async fn write_stopped(&self, reason: &str) {
        let duration_ms = self.started_at.elapsed().as_millis() as u64;
        let row = EmittedRow::new(
            "observe.stopped",
            self.spec.scope,
            &self.deps.device_id,
            json!({
                "task_id": self.spec.task_id.as_ref().map(|id| id.as_str()),
                "session": self.spec.session,
                "source": self.spec.source,
                "peer": self.spec.peer,
                "remote": self.spec.scope == "group",
                "reason": reason,
                "frames": self.frames_sent,
                "lagged": self.lagged_total,
                "duration_ms": duration_ms,
                "at_ms": now_ms(),
            }),
        );
        let _ = events::emit(
            self.deps.audit.as_ref(),
            self.deps.bus.as_deref(),
            row,
            now_ms(),
        )
        .await;
    }

    fn stop_watchers(&mut self) {
        for (_, handle) in self.state.watchers.drain() {
            handle.abort();
        }
    }

    async fn release_casts(&mut self) {
        let casts: Vec<(String, Arc<browser::CastObservation>)> =
            self.state.casts.drain().collect();
        for (target, _cast) in casts {
            // One lease, one observer: releasing it must not stop a screencast another observer
            // (or an in-flight browser.cast) still reads.
            self.deps.browser.cast_remove_observer(&target).await;
        }
    }

    /// Start watchers for every observed session that does not have one yet. Called on the
    /// initial snapshot and right after a `task.session` open, so a new session's first frame is
    /// the initial snapshot and later output is wired as soon as it appears.
    async fn attach_missing_watchers(
        &mut self,
        sig_tx: &tokio::sync::mpsc::UnboundedSender<Signal>,
    ) {
        if self.spec.task_id.is_none() {
            return;
        }
        let missing: Vec<ObservedSession> = self
            .state
            .sessions
            .values()
            .filter(|session| !self.state.watchers.contains_key(&session.id))
            .cloned()
            .collect();
        for session in missing {
            self.spawn_one_watcher(&session, sig_tx).await;
        }
    }

    async fn maintain(&mut self, sig_tx: &tokio::sync::mpsc::UnboundedSender<Signal>) {
        for (_target, cast) in self.state.casts.iter() {
            cast.keep_alive();
        }
        // Attach watchers to sessions that appeared after the lease opened.
        self.attach_missing_watchers(sig_tx).await;
        // A session whose terminal vanished between events ends here (no frame).
        let gone: Vec<String> = self
            .state
            .sessions
            .values()
            .filter(|session| {
                session
                    .terminal_id
                    .as_ref()
                    .is_some_and(|id| !self.deps.terminal.observe_alive(id))
            })
            .map(|session| session.id.clone())
            .collect();
        for id in gone {
            let _ = sig_tx.send(Signal::SessionGone(id));
        }
    }

    // ── Seeding, watchers and reconciliation ────────────────────────────────────────────────

    fn seed_event(&mut self, row: &Envelope) {
        let Some(task_id) = self.spec.task_id.as_ref() else {
            return;
        };
        let payload = &row.payload;
        let row_task = payload.get("task_id").and_then(Value::as_str);
        let trace = row
            .trace
            .as_ref()
            .and_then(|trace| trace.get("call"))
            .and_then(Value::as_str)
            .map(str::to_owned);
        match row.kind.as_str() {
            "call.started" => {
                let Some(session_id) = payload.get("session_id").and_then(Value::as_str) else {
                    return;
                };
                if row_task != Some(task_id.as_str()) {
                    return;
                }
                self.state.active_calls.insert(
                    session_id.to_owned(),
                    ActiveCall {
                        trace,
                        tool: payload
                            .get("tool")
                            .and_then(Value::as_str)
                            .map(str::to_owned),
                        client: payload
                            .get("client_name")
                            .and_then(Value::as_str)
                            .map(str::to_owned),
                    },
                );
            }
            "call.finished" | "call.denied" => {
                if let Some(session_id) = payload.get("session_id").and_then(Value::as_str) {
                    if row_task == Some(task_id.as_str()) {
                        self.state.active_calls.remove(session_id);
                    }
                }
            }
            "approval.requested" => {
                if row_task == Some(task_id.as_str()) {
                    if let Some(call) = payload.get("call").and_then(Value::as_str) {
                        self.state
                            .pending_approvals
                            .insert(call.to_owned(), approval_frame(payload));
                    }
                }
            }
            "approval.decided" => {
                if row_task == Some(task_id.as_str()) {
                    if let Some(call) = payload.get("call").and_then(Value::as_str) {
                        self.state
                            .pending_approvals
                            .insert(call.to_owned(), approval_frame(payload));
                    }
                }
            }
            _ => {}
        }
    }

    fn session_id_for_target(&self, target: &str) -> Option<String> {
        self.state
            .sessions
            .values()
            .find(|session| session.target.as_deref() == Some(target))
            .map(|session| session.id.clone())
    }

    /// Spawn the source watchers for the currently observed sessions: terminal notifiers,
    /// browser screencast frame notifiers, and the live-run change watch.
    async fn spawn_watchers(
        &mut self,
        task: &Task,
        sig_tx: &tokio::sync::mpsc::UnboundedSender<Signal>,
    ) {
        let sessions: Vec<ObservedSession> = self.state.sessions.values().cloned().collect();
        for session in sessions {
            self.spawn_one_watcher(&session, sig_tx).await;
        }
        // The live-run store's change watch wakes on any accept/append/state change; the producer
        // re-reads its own observed runs on wake.
        if self.spec.task_id.as_ref().is_some_and(|id| id == &task.id) {
            let mut changes = self.deps.runs.observe_changes();
            let tx = sig_tx.clone();
            let stopped = Arc::clone(&self.stopped);
            let handle = tokio::spawn(async move {
                while changes.changed().await.is_ok() {
                    if stopped.load(Ordering::SeqCst) {
                        break;
                    }
                    if tx.send(Signal::Runs).is_err() {
                        break;
                    }
                }
            });
            self.state.watchers.insert("__runs__".to_owned(), handle);
        }
    }

    async fn spawn_one_watcher(
        &mut self,
        session: &ObservedSession,
        sig_tx: &tokio::sync::mpsc::UnboundedSender<Signal>,
    ) {
        if self.state.watchers.contains_key(&session.id) {
            return;
        }
        let stopped = Arc::clone(&self.stopped);
        match session.kind {
            "terminal" => {
                let Some(sid) = session.terminal_id.clone() else {
                    return;
                };
                let registry = self.deps.terminal.clone();
                let id = session.id.clone();
                let tx = sig_tx.clone();
                // Start from the ring's beginning: a queued output signal only marks the session
                // dirty and the frame is always the full current screen, so output that landed
                // between the session appearing and this watcher starting is never skipped.
                let mut seen = 0;
                let handle = tokio::spawn(async move {
                    loop {
                        if stopped.load(Ordering::SeqCst) {
                            break;
                        }
                        match registry.observe_wait(&sid, seen, TERMINAL_PARK).await {
                            Ok(total) => {
                                if total != seen {
                                    seen = total;
                                    if tx.send(Signal::Terminal(id.clone())).is_err() {
                                        break;
                                    }
                                } else if !registry.observe_alive(&sid) {
                                    let _ = tx.send(Signal::SessionGone(id.clone()));
                                    break;
                                }
                            }
                            Err(_) => {
                                let _ = tx.send(Signal::SessionGone(id.clone()));
                                break;
                            }
                        }
                    }
                });
                self.state.watchers.insert(session.id.clone(), handle);
            }
            "browser" => {
                let Some(target) = session.target.clone() else {
                    return;
                };
                match self.deps.browser.begin_observe_cast(&target).await {
                    Ok(cast) => {
                        let cast = Arc::new(cast);
                        cast.keep_alive();
                        self.state.casts.insert(target.clone(), Arc::clone(&cast));
                        let tx = sig_tx.clone();
                        let stopped = Arc::clone(&stopped);
                        let handle = tokio::spawn(async move {
                            loop {
                                if stopped.load(Ordering::SeqCst) {
                                    break;
                                }
                                tokio::select! {
                                    _ = cast.changed() => {}
                                    _ = tokio::time::sleep(Duration::from_secs(15)) => {}
                                }
                                if stopped.load(Ordering::SeqCst) {
                                    break;
                                }
                                cast.keep_alive();
                                if tx.send(Signal::Browser(target.clone())).is_err() {
                                    break;
                                }
                            }
                        });
                        self.state.watchers.insert(session.id.clone(), handle);
                    }
                    Err(_) => {
                        // No live browser/page: report the session as ended rather than polling
                        // for it to appear.
                        let _ = sig_tx.send(Signal::SessionGone(session.id.clone()));
                    }
                }
            }
            _ => {}
        }
    }

    fn end_session(&mut self, id: &str, reason: &str) {
        if self.state.sessions.remove(id).is_some() {
            self.state.seq.remove(id);
            self.state.last_sig.remove(id);
            self.state.active_calls.remove(id);
            if let Some(handle) = self.state.watchers.remove(id) {
                handle.abort();
            }
            self.queue.push_event(
                "observe.session_end",
                json!({
                    "task_id": self.spec.task_id.as_ref().map(|id| id.as_str()),
                    "session_id": id,
                    "reason": reason,
                }),
            );
            if let Some(target) = id.strip_prefix("browser:") {
                let target = target.to_owned();
                self.state.casts.remove(&target);
                let browser = self.deps.browser.clone();
                tokio::spawn(async move {
                    browser.cast_remove_observer(&target).await;
                });
            }
        }
    }

    fn refresh_runs(
        &mut self,
        sig_tx: &tokio::sync::mpsc::UnboundedSender<Signal>,
        dirty: &mut BTreeSet<String>,
    ) {
        let Some(task_id) = self.spec.task_id.clone() else {
            return;
        };
        for run_id in discover_runs(&self.deps, &task_id) {
            let id = format!("run:{run_id}");
            if self.state.sessions.contains_key(&id) {
                dirty.insert(id);
                continue;
            }
            if self.state.sessions.len() >= MAX_OBSERVED_SESSIONS {
                break;
            }
            let session = ObservedSession {
                id: id.clone(),
                kind: "run",
                tool: "runs.exec".to_owned(),
                target: Some(run_id),
                terminal_id: None,
            };
            self.state.sessions.insert(id.clone(), session);
            dirty.insert(id);
        }
        let _ = sig_tx;
    }

    // ── Bus events ──────────────────────────────────────────────────────────────────────────

    fn apply_bus(
        &mut self,
        envelope: &Envelope,
        dirty: &mut BTreeSet<String>,
        task_dirty: &mut bool,
    ) -> Option<&'static str> {
        let payload = &envelope.payload;
        let kind = envelope.kind.as_str();
        let task_match = |task_id: &TaskId| -> bool {
            payload.get("task_id").and_then(Value::as_str) == Some(task_id.as_str())
        };
        // Discovery-only stream: every task.* event updates the read-only task summaries.
        if self.spec.task_id.is_none() {
            if kind.starts_with("task.") || kind == "handover" {
                *task_dirty = true;
            }
            return None;
        }
        let task_id = self.spec.task_id.clone()?;
        let trace = envelope
            .trace
            .as_ref()
            .and_then(|trace| trace.get("call"))
            .and_then(Value::as_str)
            .map(str::to_owned);
        match kind {
            "task.ended" | "task.ended_by_operator" => {
                if task_match(&task_id) {
                    return Some("task_ended");
                }
            }
            "task.expired" => {
                if task_match(&task_id) {
                    return Some("task_expired");
                }
            }
            "task.handed_over" | "handover" => {
                if task_match(&task_id) {
                    return Some("handed_over");
                }
            }
            "task.handback" => {
                if task_match(&task_id) {
                    return Some("holder_changed");
                }
            }
            "operator.paused" | "operator.resumed" => {
                if task_match(&task_id) {
                    if let Some(paused) = payload.get("paused").and_then(Value::as_bool) {
                        self.state.paused = paused;
                    }
                }
            }
            "call.started" => {
                if let Some(session_id) = payload.get("session_id").and_then(Value::as_str) {
                    if task_match(&task_id) {
                        self.state.active_calls.insert(
                            session_id.to_owned(),
                            ActiveCall {
                                trace,
                                tool: payload
                                    .get("tool")
                                    .and_then(Value::as_str)
                                    .map(str::to_owned),
                                client: payload
                                    .get("client_name")
                                    .and_then(Value::as_str)
                                    .map(str::to_owned),
                            },
                        );
                        dirty.insert(session_id.to_owned());
                    }
                }
            }
            "call.finished" | "call.denied" => {
                if task_match(&task_id) {
                    if let Some(session_id) = payload.get("session_id").and_then(Value::as_str) {
                        self.state.active_calls.remove(session_id);
                        dirty.insert(session_id.to_owned());
                    }
                }
            }
            "approval.requested" | "approval.decided" => {
                if task_match(&task_id) {
                    if let Some(call) = payload.get("call").and_then(Value::as_str) {
                        let frame = approval_frame(payload);
                        self.state
                            .pending_approvals
                            .insert(call.to_owned(), frame.clone());
                        self.queue.push_event("observe.approval", frame);
                        if let Some(session_id) = payload.get("session_id").and_then(Value::as_str)
                        {
                            dirty.insert(session_id.to_owned());
                        }
                        for session in self.state.sessions.values() {
                            if session_call(&self.state, &session.id)
                                .and_then(|call| call.trace.as_ref())
                                .is_some_and(|trace| trace == call)
                            {
                                dirty.insert(session.id.clone());
                            }
                        }
                    }
                }
            }
            "task.session" => {
                if task_match(&task_id) {
                    let state_word = payload.get("state").and_then(Value::as_str).unwrap_or("");
                    if state_word == "closed" {
                        if let Some(session_id) = payload.get("session_id").and_then(Value::as_str)
                        {
                            if self.state.sessions.contains_key(session_id) {
                                self.end_session(session_id, "closed");
                                if self.spec.session.as_deref() == Some(session_id) {
                                    return Some("session_end");
                                }
                            }
                        }
                    } else if state_word == "open" {
                        // A new session appeared under the observed task: add it (under the cap)
                        // and let the maintenance/next refresh attach its watcher.
                        if let Some(task) = self.deps.txns.task(&task_id) {
                            for session in collect_sessions(&self.deps, &task) {
                                if self.state.sessions.len() >= MAX_OBSERVED_SESSIONS {
                                    break;
                                }
                                if !self.state.sessions.contains_key(&session.id) {
                                    if self.spec.session.is_none() {
                                        let id = session.id.clone();
                                        self.state.sessions.insert(id.clone(), session);
                                        dirty.insert(id);
                                    }
                                }
                            }
                        }
                    }
                }
            }
            _ => {}
        }
        None
    }

    // ── Snapshot, discovery and frames ──────────────────────────────────────────────────────

    async fn emit_ready(&mut self) {
        let (state_word, paused) = match (&self.spec.task_id, &self.task_snapshot) {
            (Some(task_id), Some(task)) => {
                let current = self
                    .deps
                    .txns
                    .task(task_id)
                    .map(|task| (task.state.as_str().to_owned(), task.paused))
                    .unwrap_or_else(|| (task.state.as_str().to_owned(), task.paused));
                current
            }
            _ => ("discovering".to_owned(), false),
        };
        let sessions: Vec<Value> = self
            .state
            .sessions
            .values()
            .map(|session| {
                let task = self.task_snapshot.as_ref();
                match task {
                    Some(task) => session_ready_json(&self.state, task, session),
                    None => json!({
                        "session_id": session.id,
                        "kind": session.kind,
                        "tool": session.tool,
                        "call": null,
                        "client": null,
                        "state": "idle",
                    }),
                }
            })
            .collect();
        let pending_approvals = self
            .state
            .pending_approvals
            .values()
            .filter(|approval| approval.get("state").and_then(Value::as_str) == Some("pending"))
            .count();
        let ready = json!({
            "source": self.spec.source,
            "device_id": self.deps.device_id,
            "task_id": self.spec.task_id.as_ref().map(|id| id.as_str()),
            "state": state_word,
            "paused": paused,
            "sessions": sessions,
            "pending_approvals": pending_approvals,
            "fps": FPS,
            "max_frame_bytes": MAX_IMAGE_BYTES,
            "caps": {
                "connections": MAX_CONNECTIONS,
                "per_task": MAX_PER_TASK,
                "sessions": MAX_OBSERVED_SESSIONS,
                "queue": MAX_QUEUE,
                "terminal_lines": TERMINAL_MAX_LINES,
                "terminal_bytes": TERMINAL_MAX_BYTES,
                "run_bytes": RUN_MAX_BYTES,
                "image_bytes": MAX_IMAGE_BYTES,
                "image_width": MAX_IMAGE_WIDTH,
                "image_height": MAX_IMAGE_HEIGHT,
            },
        });
        self.queue.push_event("observe.ready", ready);
    }

    fn emit_pending_approvals(&mut self, task: &Task) {
        let list = self.deps.operator.approvals.list(Some(task.id.as_str()));
        if let Some(pending) = list.get("pending").and_then(Value::as_array) {
            for approval in pending {
                if let Some(filter) = &self.spec.session {
                    let approval_session = approval.get("session_id").and_then(Value::as_str);
                    if approval_session.is_some() && approval_session != Some(filter.as_str()) {
                        continue;
                    }
                }
                let frame = approval_frame(approval);
                if let Some(call) = frame.get("call").and_then(Value::as_str) {
                    self.state
                        .pending_approvals
                        .insert(call.to_owned(), frame.clone());
                }
                self.queue.push_event("observe.approval", frame);
            }
        }
    }

    /// Group discovery: push the read-only task summaries (all live/recent tasks, bounded).
    fn emit_task_discovery(&mut self, initial: bool) {
        let tasks: Vec<Value> = self
            .deps
            .txns
            .tasks()
            .iter()
            .take(32)
            .map(remote_task_summary)
            .collect();
        if initial {
            for task in &tasks {
                if let Some(id) = task.get("task_id").and_then(Value::as_str) {
                    let _ = self.state.task_sig.insert(id.to_owned(), value_sig(task));
                }
            }
            self.queue
                .push_event("observe.tasks", json!({ "tasks": tasks }));
        } else {
            for task in tasks {
                let Some(id) = task
                    .get("task_id")
                    .and_then(Value::as_str)
                    .map(str::to_owned)
                else {
                    continue;
                };
                let sig = value_sig(&task);
                if self.state.task_sig.get(&id).copied() != Some(sig) {
                    self.state.task_sig.insert(id, sig);
                    self.queue
                        .push_event("observe.task", json!({ "task": task }));
                }
            }
        }
    }

    /// Emit frames for every dirty session at one coalesced tick. Returns whether any frame was
    /// pushed.
    async fn emit_dirty(&mut self, dirty: &mut BTreeSet<String>, task_dirty: &mut bool) -> bool {
        let ids: Vec<String> = dirty.iter().cloned().collect();
        dirty.clear();
        let mut pushed = false;
        for id in ids {
            if self.emit_session_frame(&id).await {
                pushed = true;
            }
        }
        if self.spec.task_id.is_none() {
            if *task_dirty {
                *task_dirty = false;
                self.emit_task_discovery(false);
            }
        }
        pushed
    }

    async fn emit_session_frame(&mut self, id: &str) -> bool {
        let Some(session) = self.state.sessions.get(id).cloned() else {
            return false;
        };
        let task_id = match self.spec.task_id.clone() {
            Some(id) => id,
            None => return false,
        };
        let task_client = self
            .task_snapshot
            .as_ref()
            .and_then(task_client_name)
            .or_else(|| {
                self.deps
                    .txns
                    .task(&task_id)
                    .and_then(|task| task_client_name(&task))
            });
        let at_ms = now_ms();
        let build = |body: Value, sig: String, state: &mut SignalState| -> Option<Value> {
            let call = session_call(state, id);
            let call_trace = call.and_then(|call| call.trace.clone());
            let waiting = call_trace.as_ref().is_some_and(|trace| {
                state.pending_approvals.get(trace).is_some_and(|approval| {
                    approval.get("state").and_then(Value::as_str) == Some("pending")
                })
            });
            let frame_state = if waiting {
                "waiting_approval"
            } else if call.is_some() {
                "running"
            } else {
                "idle"
            };
            let tool = call
                .and_then(|call| call.tool.clone())
                .unwrap_or_else(|| session.tool.clone());
            let client = call
                .and_then(|call| call.client.clone())
                .or_else(|| task_client.clone());
            // The signature covers the frame's metadata as well as its body: a call starting or
            // finishing (or an approval state change) changes tool/call/client/state even when the
            // screen or run tail is unchanged, and the page must see that transition.
            let full_sig = frame_signature(
                &sig,
                frame_state,
                &tool,
                call_trace.as_deref(),
                client.as_deref(),
            );
            if state.last_sig.get(id).map(String::as_str) == Some(full_sig.as_str()) {
                return None;
            }
            let seq = {
                let next = state.seq.entry(id.to_owned()).or_insert(0);
                *next += 1;
                *next
            };
            state.last_sig.insert(id.to_owned(), full_sig);
            Some(json!({
                "task_id": task_id.as_str(),
                "session_id": session.id,
                "kind": session.kind,
                "tool": tool,
                "call": call_trace,
                "client": client,
                "state": frame_state,
                "seq": seq,
                "at_ms": at_ms,
                "frame": body,
            }))
        };
        match session.kind {
            "terminal" => {
                let Some(sid) = session.terminal_id.as_ref() else {
                    return false;
                };
                let Ok((text, _total, truncated)) =
                    self.deps
                        .terminal
                        .observe_screen(sid, TERMINAL_MAX_LINES, TERMINAL_MAX_BYTES)
                else {
                    self.end_session(id, "closed");
                    return false;
                };
                let lines = if text.is_empty() {
                    0
                } else {
                    text.lines().count()
                };
                let sig = format!("t:{}:{}", text, truncated);
                let body = json!({
                    "format": "text",
                    "text": text,
                    "lines": lines,
                    "bytes": text.len(),
                    "truncated": truncated,
                });
                if let Some(frame) = build(body, sig, &mut self.state) {
                    self.queue.push_event("observe.frame", frame);
                    self.frames_sent += 1;
                    return true;
                }
                false
            }
            "browser" => {
                let Some(target) = session.target.clone() else {
                    return false;
                };
                let cast_frame = self.state.casts.get(&target).and_then(|cast| cast.latest());
                if let Some(cast) = cast_frame {
                    let decoded = cast.data.len().saturating_mul(3) / 4;
                    if !image_within_caps(decoded, cast.width, cast.height) {
                        let sig = format!("rejected:{}", cast.at_ms);
                        if self.state.last_sig.get(id).map(String::as_str) != Some(sig.as_str()) {
                            self.state.last_sig.insert(id.to_owned(), sig);
                            self.lagged_total += 1;
                            self.queue.push_lagged(1, "oversize");
                        }
                        return false;
                    }
                    let sig = format!(
                        "j:{}:{}:{}:{}",
                        cast.at_ms,
                        cast.width,
                        cast.height,
                        cast.data.len()
                    );
                    let body = json!({
                        "format": "image",
                        "mime": "image/jpeg",
                        "data": cast.data,
                        "width": cast.width,
                        "height": cast.height,
                        "bytes": decoded,
                        "stream": true,
                    });
                    if let Some(frame) = build(body, sig, &mut self.state) {
                        self.queue.push_event("observe.frame", frame);
                        self.frames_sent += 1;
                        return true;
                    }
                    return false;
                }
                // First frame: a one-shot existing-page screenshot, only while no cast frame has
                // arrived yet (never launches a browser or opens a page).
                if !self.state.first_frames.contains_key(&target) {
                    match self.deps.browser.observe_screenshot(&target).await {
                        Ok(shot) => {
                            let (width, height) = png_dims(&shot.data).unwrap_or((0, 0));
                            if !image_within_caps(shot.bytes, width, height) {
                                self.state.first_frames.insert(target.clone(), Value::Null);
                                self.lagged_total += 1;
                                self.queue.push_lagged(1, "oversize");
                                return false;
                            }
                            let body = json!({
                                "format": "image",
                                "mime": "image/png",
                                "data": shot.data,
                                "width": width,
                                "height": height,
                                "bytes": shot.bytes,
                                "stream": false,
                            });
                            self.state.first_frames.insert(target.clone(), body.clone());
                            let sig = format!("png:{}", value_sig(&body));
                            if let Some(frame) = build(body, sig, &mut self.state) {
                                self.queue.push_event("observe.frame", frame);
                                self.frames_sent += 1;
                                return true;
                            }
                        }
                        Err(_) => {
                            // No live browser/page yet: wait for the cast watcher; do not poll.
                            self.state.first_frames.insert(target.clone(), Value::Null);
                        }
                    }
                }
                false
            }
            "run" => {
                let Some(run_id) = session.target.clone() else {
                    return false;
                };
                let Some(obs) = self.deps.runs.observe_run(&run_id, RUN_MAX_BYTES) else {
                    self.end_session(id, "run_removed");
                    return false;
                };
                let sig = format!(
                    "r:{}:{}:{}:{}",
                    obs.state,
                    obs.total_bytes,
                    obs.truncated,
                    obs.tail.len()
                );
                let body = json!({
                    "format": "run",
                    "run_id": run_id,
                    "run_state": obs.state,
                    "tail": obs.tail,
                    "lines": if obs.tail.is_empty() { 0 } else { obs.tail.lines().count() },
                    "bytes": obs.tail.len(),
                    "truncated": obs.truncated,
                });
                if let Some(frame) = build(body, sig, &mut self.state) {
                    self.queue.push_event("observe.frame", frame);
                    self.frames_sent += 1;
                    return true;
                }
                false
            }
            _ => false,
        }
    }
}

/// The `observe.approval` frame shape (read-only display fields only; never arguments).
fn approval_frame(approval: &Value) -> Value {
    let state = approval
        .get("state")
        .and_then(Value::as_str)
        .unwrap_or("pending");
    let state = match state {
        "allowed_once" | "denied" | "expired" | "cancelled" | "unavailable" | "pending" => state,
        _ => "pending",
    };
    json!({
        "task_id": approval.get("task_id").cloned().unwrap_or(Value::Null),
        "session_id": approval.get("session_id").cloned().unwrap_or(Value::Null),
        "call": approval.get("call").cloned().unwrap_or(Value::Null),
        "tool": approval.get("tool").and_then(Value::as_str).unwrap_or(""),
        "args_summary": approval.get("args_summary").and_then(Value::as_str).unwrap_or(""),
        "state": state,
        "expires_at_ms": approval.get("expires_at_ms").cloned().unwrap_or(Value::Null),
    })
}

/// The read-only summary a remote page may see: state/title/plan/counters/paused/ai_detached and
/// sessions. Never holder, credential, client or call-argument details.
pub(crate) fn remote_task_summary(task: &Task) -> Value {
    let sessions: Vec<Value> = task
        .sessions
        .values()
        .map(|session| {
            json!({
                "session_id": session.id,
                "id": session.id,
                "kind": session.kind,
                "tool": session.tool,
                "state": session.state,
                "started_at_ms": session.started_at_ms,
            })
        })
        .collect();
    let mut summary = json!({
        "task_id": task.id.as_str(),
        "title": task.title,
        "state": task.state.as_str(),
        "origin": task.origin.as_str(),
        "paused": task.paused,
        "plan": task.plan_json(),
        "current_step": task.current_step,
        "started_at_ms": task.started_at_ms,
        "updated_at_ms": task.last_activity_ms,
        "last_activity_ms": task.last_activity_ms,
        "ai_detached": task.ai_detached,
        "detached_at_ms": task.detached_at_ms,
        "calls": task.calls,
        "failures": task.failures,
        "refusals": task.refusals,
        "approvals": task.approvals,
        "sessions": sessions,
    });
    if task.is_running() {
        summary["idle_expires_at_ms"] = json!(task.idle_expires_at_ms());
    }
    if let Some(ended) = task.ended_at_ms {
        summary["ended_at_ms"] = json!(ended);
        summary["duration_ms"] = json!(task.duration_ms());
    }
    if let Some(handed) = task.handed_over_at_ms {
        summary["handed_over_at_ms"] = json!(handed);
    }
    if let Some(reason) = &task.reason {
        summary["reason"] = json!(reason);
    }
    summary
}

fn value_sig(value: &Value) -> u64 {
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    value.to_string().hash(&mut hasher);
    hasher.finish()
}

/// PNG width/height from the base64 image header (big-endian at bytes 16..24), when it is a PNG.
fn png_dims(base64_data: &str) -> Option<(u64, u64)> {
    let prefix = base64_data.get(..32)?;
    let bytes = base64::engine::general_purpose::STANDARD
        .decode(prefix)
        .ok()?;
    if bytes.len() < 24 || &bytes[..8] != b"\x89PNG\r\n\x1a\n" {
        return None;
    }
    let width = u32::from_be_bytes([bytes[16], bytes[17], bytes[18], bytes[19]]) as u64;
    let height = u32::from_be_bytes([bytes[20], bytes[21], bytes[22], bytes[23]]) as u64;
    Some((width, height))
}

/// Whether one browser image frame fits the observation caps: decoded bytes ≤ [`MAX_IMAGE_BYTES`]
/// and dimensions ≤ [`MAX_IMAGE_WIDTH`] × [`MAX_IMAGE_HEIGHT`] (0 means "not reported").
pub(crate) fn image_within_caps(bytes: usize, width: u64, height: u64) -> bool {
    let dims_ok =
        (width == 0 || width <= MAX_IMAGE_WIDTH) && (height == 0 || height <= MAX_IMAGE_HEIGHT);
    bytes <= MAX_IMAGE_BYTES && dims_ok
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn the_queue_drops_the_oldest_and_reports_observe_lagged() {
        let queue = EventQueue::new(Some("task-1"));
        for index in 0..(MAX_QUEUE + 6) {
            queue.push_event("observe.frame", json!({ "seq": index }));
        }
        let mut events: Vec<(String, Value)> = Vec::new();
        while let Some(bytes) = queue.pop() {
            let text = String::from_utf8(bytes.to_vec()).unwrap();
            let mut lines = text.lines();
            let event = lines
                .next()
                .unwrap()
                .trim_start_matches("event: ")
                .to_owned();
            let data =
                serde_json::from_str::<Value>(lines.next().unwrap().trim_start_matches("data: "))
                    .unwrap();
            events.push((event, data));
        }
        assert!(
            events.len() <= MAX_QUEUE,
            "queue stayed bounded: {}",
            events.len()
        );
        let lagged: Vec<&Value> = events
            .iter()
            .filter(|(event, _)| event == "observe.lagged")
            .map(|(_, data)| data)
            .collect();
        assert!(
            !lagged.is_empty(),
            "a dropped event is reported: {events:?}"
        );
        let dropped: u64 = lagged
            .iter()
            .filter_map(|data| data.get("dropped").and_then(Value::as_u64))
            .sum();
        assert!(dropped >= 1, "dropped count is reported: {lagged:?}");
        assert_eq!(lagged[0]["task_id"], "task-1");
        let seqs: Vec<u64> = events
            .iter()
            .filter(|(event, _)| event == "observe.frame")
            .filter_map(|(_, data)| data.get("seq").and_then(Value::as_u64))
            .collect();
        assert!(
            seqs.contains(&0) == false,
            "the oldest event was dropped: {seqs:?}"
        );
        assert!(
            seqs.contains(&(MAX_QUEUE as u64 + 5)),
            "the newest event is kept: {seqs:?}"
        );
    }

    #[test]
    fn image_caps_reject_oversize_bytes_and_oversized_dimensions() {
        assert!(image_within_caps(MAX_IMAGE_BYTES, 1920, 1200));
        assert!(image_within_caps(1024, 0, 0));
        assert!(!image_within_caps(MAX_IMAGE_BYTES + 1, 800, 600));
        assert!(!image_within_caps(1024, MAX_IMAGE_WIDTH + 1, 600));
        assert!(!image_within_caps(1024, 800, MAX_IMAGE_HEIGHT + 1));
    }

    #[test]
    fn png_dimensions_come_from_the_png_header() {
        // PNG magic + IHDR length/type + width 1280, height 720.
        let mut header = Vec::new();
        header.extend_from_slice(b"\x89PNG\r\n\x1a\n");
        header.extend_from_slice(&[0, 0, 0, 13]);
        header.extend_from_slice(b"IHDR");
        header.extend_from_slice(&1280u32.to_be_bytes());
        header.extend_from_slice(&720u32.to_be_bytes());
        header.extend_from_slice(&[8, 6, 0, 0, 0]);
        let encoded = base64::engine::general_purpose::STANDARD.encode(&header);
        assert_eq!(png_dims(&encoded), Some((1280, 720)));
        assert_eq!(png_dims("not-a-png"), None);
    }

    #[test]
    fn frame_signature_changes_on_metadata_only_transitions() {
        let base = frame_signature(
            "t:same-screen:false",
            "running",
            "terminal.read",
            Some("call-1"),
            Some("ai"),
        );
        assert_eq!(
            base,
            frame_signature(
                "t:same-screen:false",
                "running",
                "terminal.read",
                Some("call-1"),
                Some("ai"),
            ),
            "unchanged body and metadata keep one signature"
        );
        // Same body, different metadata: each field alone must produce a new signature so the
        // transition is emitted rather than suppressed as a duplicate frame.
        for changed in [
            frame_signature(
                "t:same-screen:false",
                "idle",
                "terminal.read",
                Some("call-1"),
                Some("ai"),
            ),
            frame_signature(
                "t:same-screen:false",
                "waiting_approval",
                "terminal.read",
                Some("call-1"),
                Some("ai"),
            ),
            frame_signature(
                "t:same-screen:false",
                "running",
                "terminal.write",
                Some("call-1"),
                Some("ai"),
            ),
            frame_signature(
                "t:same-screen:false",
                "running",
                "terminal.read",
                Some("call-2"),
                Some("ai"),
            ),
            frame_signature(
                "t:same-screen:false",
                "running",
                "terminal.read",
                None,
                Some("ai"),
            ),
            frame_signature(
                "t:same-screen:false",
                "running",
                "terminal.read",
                Some("call-1"),
                Some("other"),
            ),
            frame_signature(
                "t:same-screen:false",
                "running",
                "terminal.read",
                Some("call-1"),
                None,
            ),
        ] {
            assert_ne!(
                base, changed,
                "a metadata-only change is a new frame signature"
            );
        }
    }
}

/// Map an open refusal to the closed JSON answer (never SSE bytes).
pub(crate) fn open_error_response(error: OpenError) -> Response {
    let (status, code, message) = match error {
        OpenError::TaskUnknown => (
            StatusCode::NOT_FOUND,
            "task_unknown",
            "no live task with that id exists on this device",
        ),
        OpenError::TaskEnded => (
            StatusCode::CONFLICT,
            "task_ended",
            "the task already ended; observation is closed",
        ),
        OpenError::TaskHandedOver => (
            StatusCode::CONFLICT,
            "task_handed_over",
            "the task is handed over to the operator; observation is closed",
        ),
        OpenError::UnknownSession => (
            StatusCode::NOT_FOUND,
            "observe_unknown_session",
            "no live observed session with that id belongs to the task",
        ),
        OpenError::Limit => (
            StatusCode::SERVICE_UNAVAILABLE,
            "observe_limit",
            "the observation connection limit is reached; retry shortly",
        ),
        OpenError::AuditUnavailable => (
            StatusCode::SERVICE_UNAVAILABLE,
            "audit_unavailable",
            "the observation lease could not be audited; nothing was opened",
        ),
    };
    let mut response = (
        status,
        axum::Json(json!({ "error": code, "message": message })),
    )
        .into_response();
    if matches!(error, OpenError::Limit) {
        response
            .headers_mut()
            .insert(header::RETRY_AFTER, HeaderValue::from_static("2"));
    }
    response
}

/// Open an observation lease for an already-validated request and answer with its SSE body.
pub(crate) async fn stream_local(
    deps: &ObserveDeps,
    task_id: TaskId,
    filter: Option<String>,
) -> Response {
    let (task, mut sessions) = match prepare_local(deps, &task_id, filter.as_deref()) {
        Ok(found) => found,
        Err(error) => return open_error_response(error),
    };
    if filter.is_some() {
        sessions.retain(|session| filter.as_deref() == Some(session.id.as_str()));
    }
    let spec = LeaseSpec {
        scope: "local",
        source: "local",
        task_id: Some(task_id),
        session: filter,
        peer: None,
    };
    match open_lease(deps, spec, sessions, Some(task)).await {
        Ok(queue) => sse_response(queue),
        Err(error) => open_error_response(error),
    }
}
