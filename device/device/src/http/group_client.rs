//! The device's group client: `<data>/group-client.json`, the mesh group-RPC dial, and the
//! in-process hub local-admin path.
//!
//! A member machine keeps one small document under its data directory naming the group host's
//! mesh peer id (the host's "Group address"):
//!
//! ```json
//! { "host_peer_id": "<64 hex>", "group_name": "Local", "role": "member", "local_admin": false }
//! ```
//!
//! `host_peer_id` alone is an auto-join candidate: an upgraded device may have been seeded with
//! the host's peer id before a join code was redeemed. Control facts never teach it (they are
//! replayable and their sender is not the hub identity); the explicit `POST /api/group/join` and
//! upgrade seeding are the only writers of `host_peer_id`. The status read dials that host and
//! only reports `joined` once the host says the caller has a role (see [`super::group`]).
//!
//! # Transport
//!
//! The group host is reached over the device's existing mesh session, never a public origin. The
//! [`DialSlot`](crate::mesh::DialSlot) `http::serve` already publishes (the same one the entry's
//! target forwarder reads) is cloned into `AppState` at router assembly; a request is one
//! [`Frame`] with `Kind::Req` whose payload is `{"group":{"op","params","id"}}`, and the answer is
//! the matching `Kind::Res` carrying `{"group":{"ok","op","id","result"|"error"}}`. The peer that
//! answers is the mesh channel's authenticated peer — the frame never names a caller.
//!
//! On the group host itself the page's calls are dispatched **in-process** as the local admin
//! (`crate::mesh::group_local_call`), never by dialing the mesh to itself. The mesh hook returns
//! `None` when this process serves no group host, in which case the client falls back to the
//! configured host dial.
//!
//! Every call is bounded: status, fleet, audit, tokens, epoch and heartbeat give the host five
//! seconds and mutating actions eight (re-derived from the 2.2.0 canary measurements: host status
//! reads took 1.4–2.1 s and the old 2 s budget flapped to cached `reachable:false`), while the
//! page waits 7 s for a read and 10 s for an action (`GROUP_READ_REQUEST_MS` /
//! `GROUP_ACTION_REQUEST_MS` in `console-page/web/src/localApi.ts`), so the page reads the
//! device's named answer instead of aborting silently. Remote MCP calls keep `30`/`60`/`630`
//! seconds depending on the request (see [`mcp_budget`], the same rule the host's target dial
//! uses: [`crate::entry::mcp::forward::call_budget`]). A silent host is a typed timeout, never a
//! hung page.

use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use summrise_mesh::{Frame, Kind};

use super::app_state::AppState;

/// The group client document under `<data>`.
pub(crate) const GROUP_CLIENT_FILE: &str = "group-client.json";

/// Read budgets: status, fleet, audit, tokens, epoch.
///
/// Re-derived from the 2026-12-18 2.2.0 canary closeout: host `/api/group/status` reads over the
/// mesh path took 1.4–2.1 s (84T: 2080/2002/1825/1521/1556 ms; 9VH: 1934/1855/1456/1511/2002 ms),
/// and the old 2 s budget timed out at the tail and flapped to cached `reachable:false`. Five
/// seconds is the measured worst case plus ~2.4 s of margin for a cold first read, and stays
/// under the page's 7 s group read bound (`GROUP_READ_REQUEST_MS`) so the page receives the
/// device's named answer (cached `reachable:false` / `503 host_unreachable`) rather than aborting.
pub(crate) const READ_BUDGET: Duration = Duration::from_secs(5);
/// Mutating action budget: join, create, enroll, pair, pair.redeem, rename, leave, token
/// create/revoke, machine remove.
///
/// Re-derived from the same measured 1.4–2.1 s host RPC path: eight seconds covers a cold or
/// slow host with room for the host-side mutation, stays bounded so a dead action is reported
/// promptly, and stays under the page's 10 s group action bound (`GROUP_ACTION_REQUEST_MS`) so
/// the page always gets a named answer instead of abandoning a mutation with an unknown outcome.
pub(crate) const ACTION_BUDGET: Duration = Duration::from_secs(8);
/// One heartbeat: presence only.
///
/// Five seconds clears the measured 1.4–2.1 s host RPC with the same margin as a status read and
/// is well under [`HEARTBEAT_INTERVAL`], so a dead host is noticed within the next tick rather
/// than queueing heartbeats behind each other.
pub(crate) const HEARTBEAT_BUDGET: Duration = Duration::from_secs(5);
/// How often the presence heartbeat runs while this machine has a confirmed group.
pub(crate) const HEARTBEAT_INTERVAL: Duration = Duration::from_secs(15);

/// The host's mesh peer id is a 64-character hex Ed25519 public key.
const PEER_ID_LEN: usize = 64;

/// The group client document (`<data>/group-client.json`).
///
/// Only `host_peer_id` is required. `group_name`/`role` are the last confirmed membership facts
/// (used to answer a bounded "unreachable" status while the host is down); `local_admin` is true
/// only on the machine that runs the group host. Unknown keys a future build writes are ignored
/// on read; a rewrite writes these fields only.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct GroupClientConfig {
    /// The group host's mesh peer id (the host's "Group address").
    pub(crate) host_peer_id: String,
    /// The last confirmed group name; absent means an auto-join candidate.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) group_name: Option<String>,
    /// The last confirmed role at the host (`"admin"` or `"member"`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) role: Option<String>,
    /// True when this machine runs the group host (the hub local-admin path).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) local_admin: Option<bool>,
}

/// Normalize a group address: 64 hex characters, case-insensitive on input, lowercase on the wire.
pub(crate) fn normalize_peer_id(text: &str) -> Option<String> {
    let trimmed = text.trim();
    if trimmed.len() == PEER_ID_LEN && trimmed.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        Some(trimmed.to_ascii_lowercase())
    } else {
        None
    }
}

fn config_path(data: &Path) -> std::path::PathBuf {
    data.join(GROUP_CLIENT_FILE)
}

/// Read `<data>/group-client.json`. `None` when the file is missing, unreadable, not an object,
/// or has no valid `host_peer_id` — a corrupt document is treated as "not configured" rather
/// than guessed at.
pub(crate) fn load_client_config(data: &Path) -> Option<GroupClientConfig> {
    let bytes = std::fs::read(config_path(data)).ok()?;
    let value: Value = serde_json::from_slice(&bytes).ok()?;
    let object = value.as_object()?;
    let raw_host = object.get("host_peer_id")?.as_str()?;
    let host_peer_id = normalize_peer_id(raw_host)?;
    let group_name = object
        .get("group_name")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|name| !name.is_empty())
        .map(str::to_owned);
    let role = object
        .get("role")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|role| *role == "admin" || *role == "member")
        .map(str::to_owned);
    let local_admin = object.get("local_admin").and_then(Value::as_bool);
    Some(GroupClientConfig {
        host_peer_id,
        group_name,
        role,
        local_admin,
    })
}

/// Write `<data>/group-client.json` atomically with mode `0600`: a same-directory temporary file
/// is written, synced and renamed over the target, so a reader never sees a half document.
pub(crate) fn save_client_config(data: &Path, config: &GroupClientConfig) -> std::io::Result<()> {
    use std::io::Write as _;

    std::fs::create_dir_all(data)?;
    static NEXT_TMP: AtomicU64 = AtomicU64::new(1);
    let tmp = data.join(format!(
        ".group-client.json.tmp-{}-{}",
        std::process::id(),
        NEXT_TMP.fetch_add(1, Ordering::Relaxed)
    ));
    let mut body = serde_json::to_vec_pretty(config)
        .map_err(|error| std::io::Error::new(std::io::ErrorKind::InvalidData, error))?;
    body.push(b'\n');

    let write = || -> std::io::Result<()> {
        let mut options = std::fs::OpenOptions::new();
        options.write(true).create(true).truncate(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt as _;
            options.mode(0o600);
        }
        let mut file = options.open(&tmp)?;
        // An existing temp file (a crashed earlier write reused the same pid/seq) keeps its old
        // mode through `open`; set it explicitly on every path.
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            std::fs::set_permissions(&tmp, std::fs::Permissions::from_mode(0o600))?;
        }
        file.write_all(&body)?;
        file.sync_all()?;
        drop(file);
        std::fs::rename(&tmp, config_path(data))?;
        Ok(())
    };
    let result = write();
    if result.is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
    result
}

/// Remove `<data>/group-client.json` (leave). A missing file is already the desired state.
pub(crate) fn clear_client_config(data: &Path) -> std::io::Result<()> {
    match std::fs::remove_file(config_path(data)) {
        Ok(()) => Ok(()),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(error),
    }
}

/// Why one group RPC did not answer with a result.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum GroupCallError {
    /// No group client document on this machine (and no in-process host).
    NoConfig,
    /// No mesh session is up, so the host cannot be dialed.
    NoMesh,
    /// The host did not answer inside the budget.
    Timeout,
    /// The dial or the frame exchange failed.
    Unreachable(String),
    /// The host answered something that is not the group envelope.
    Protocol(String),
    /// The host answered the closed error envelope (`{"ok":false,"error":{...}}`).
    Host { code: String, message: String },
}

impl GroupCallError {
    /// A stable machine code for the local error envelope.
    #[cfg_attr(not(test), allow(dead_code))]
    pub(crate) fn code(&self) -> &str {
        match self {
            GroupCallError::NoConfig => "not_joined",
            GroupCallError::NoMesh => "host_unreachable",
            GroupCallError::Timeout => "host_timeout",
            GroupCallError::Unreachable(_) => "host_unreachable",
            GroupCallError::Protocol(_) => "group_protocol",
            GroupCallError::Host { code, .. } => code,
        }
    }

    /// One human sentence for the page (never a token, never a header).
    pub(crate) fn message(&self) -> String {
        match self {
            GroupCallError::NoConfig => "this machine is not in a group".to_owned(),
            GroupCallError::NoMesh => {
                "this machine's mesh link is not joined, so the group host cannot be reached"
                    .to_owned()
            }
            GroupCallError::Timeout => "the group host did not answer in time".to_owned(),
            GroupCallError::Unreachable(reason) => {
                format!("the group host could not be reached: {reason}")
            }
            GroupCallError::Protocol(reason) => {
                format!("the group host answered with something this page cannot read: {reason}")
            }
            GroupCallError::Host { message, .. } => message.clone(),
        }
    }
}

/// The `host_unreachable` family: no mesh, dial failure, timeout, or a host that is not serving
/// group RPC yet. The last covers the boot window between the mesh listener coming up and the
/// entry installing the group host (`group_disabled`) and a host with no group backend
/// (`group_host_unavailable`): a member sees the bounded cached `reachable:false` status and
/// `/mcp/all` answers `503 host_unreachable` with `Retry-After`, never a 503 that reads as
/// "not joined". The page shows a named failure instead of hanging.
pub(crate) fn is_unreachable(error: &GroupCallError) -> bool {
    match error {
        GroupCallError::NoMesh | GroupCallError::Timeout | GroupCallError::Unreachable(_) => true,
        GroupCallError::Host { code, .. } => {
            matches!(code.as_str(), "group_disabled" | "group_host_unavailable")
        }
        GroupCallError::NoConfig | GroupCallError::Protocol(_) => false,
    }
}

fn next_request_id() -> u64 {
    static NEXT_ID: AtomicU64 = AtomicU64::new(1);
    NEXT_ID.fetch_add(1, Ordering::Relaxed)
}

/// The raw group request frame payload: `{"group":{"op","params","id"}}`.
fn request_for(op: &str, params: Value, id: u64) -> Value {
    json!({ "group": { "op": op, "params": params, "id": id } })
}

/// The serialized byte length of the mesh frame one group request rides:
/// `{"kind":"req","id":N,"payload":{"group":{"op","params","id":N}}}` — the same frame
/// [`GroupClient::dial`] sends.
///
/// The measurement uses a 20-digit (`u64::MAX`) frame id, the widest one a `u64` request id can
/// be, so it is conservative by at most 19 bytes and can never accept a frame over the mesh's
/// 1 MiB cap. The MCP routes use it before dialing to answer `413 payload_too_large` for a call
/// that could never fit in one group frame instead of reporting a deterministic size refusal as
/// a retryable host outage.
pub(crate) fn group_request_frame_bytes(op: &str, params: &Value) -> usize {
    let id = u64::MAX;
    let frame = Frame {
        kind: Kind::Req,
        id,
        payload: request_for(op, params.clone(), id),
    };
    serde_json::to_vec(&frame)
        .map(|encoded| encoded.len())
        .unwrap_or(usize::MAX)
}

/// Parse the host's answer envelope into its `result`, or the closed host error.
fn parse_response(response: &Value) -> Result<Value, GroupCallError> {
    let group = response
        .get("group")
        .and_then(Value::as_object)
        .ok_or_else(|| {
            GroupCallError::Protocol("the answer carried no group envelope".to_owned())
        })?;
    match group.get("ok").and_then(Value::as_bool) {
        Some(true) => Ok(group.get("result").cloned().unwrap_or(Value::Null)),
        Some(false) => {
            let error = group.get("error");
            let code = error
                .and_then(|error| error.get("code"))
                .and_then(Value::as_str)
                .or_else(|| error.and_then(Value::as_str))
                .unwrap_or("group_error")
                .to_owned();
            let message = error
                .and_then(|error| error.get("message"))
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|message| !message.is_empty())
                .unwrap_or("the group host refused the request")
                .to_owned();
            Err(GroupCallError::Host { code, message })
        }
        None => Err(GroupCallError::Protocol(
            "the group envelope carried no ok flag".to_owned(),
        )),
    }
}

fn short_reason(reason: impl std::fmt::Display) -> String {
    let text = reason.to_string();
    let mut short: String = text.chars().take(160).collect();
    if text.chars().count() > 160 {
        short.push('…');
    }
    short
}

/// The local in-process host call: the hub's `group_local_call`, or a test transport.
async fn local_call(request: &Value) -> Option<Value> {
    #[cfg(test)]
    {
        let handler = TEST_LOCAL
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clone();
        if let Some(handler) = handler {
            return handler(request);
        }
        // A test seam owns the transport: the mesh's process-global host (other modules' tests
        // may install one concurrently) is deliberately out of view.
        if TEST_SEAM_DEPTH.load(Ordering::SeqCst) > 0 {
            return None;
        }
    }
    crate::mesh::group_local_call(request).await
}

/// Whether this process serves the group host in-process (the hub's local page path).
pub(crate) fn local_group_available() -> bool {
    #[cfg(test)]
    {
        if TEST_LOCAL
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .is_some()
        {
            return true;
        }
        if TEST_SEAM_DEPTH.load(Ordering::SeqCst) > 0 {
            return false;
        }
    }
    crate::mesh::installed_group_host().is_some()
}

/// A borrowed view of the group client's two inputs: the data directory (config document) and
/// the mesh dial slot. Production builds it from [`AppState`]; tests build it from a temp dir and
/// an empty slot.
#[derive(Clone, Copy)]
pub(crate) struct GroupClient<'a> {
    data: &'a Path,
    dial: &'a crate::mesh::DialSlot,
}

impl<'a> GroupClient<'a> {
    pub(crate) fn new(data: &'a Path, dial: &'a crate::mesh::DialSlot) -> Self {
        Self { data, dial }
    }

    pub(crate) fn from_state(app: &'a AppState) -> Self {
        Self {
            data: &app.data,
            dial: &app.group_dial,
        }
    }

    /// Call one group op against this machine's group: the in-process local admin when a group
    /// host is installed here (or a test transport answers), otherwise the configured host over
    /// the mesh.
    pub(crate) async fn call(
        &self,
        op: &str,
        params: Value,
        budget: Duration,
    ) -> Result<Value, GroupCallError> {
        let id = next_request_id();
        let request = request_for(op, params, id);
        if let Some(response) = local_call(&request).await {
            return parse_response(&response);
        }
        let config = load_client_config(self.data).ok_or(GroupCallError::NoConfig)?;
        self.dial(&config.host_peer_id, id, &request, budget).await
    }

    /// Call one group op against an explicit host peer id (the join path: the host is named by
    /// the request, not yet by the local config document).
    pub(crate) async fn call_to(
        &self,
        host_peer_id: &str,
        op: &str,
        params: Value,
        budget: Duration,
    ) -> Result<Value, GroupCallError> {
        let id = next_request_id();
        let request = request_for(op, params, id);
        self.dial(host_peer_id, id, &request, budget).await
    }

    /// Dial `host_peer_id` on the serving mesh session, send one group request frame and wait
    /// for the answer frame, all inside `budget`.
    async fn dial(
        &self,
        host_peer_id: &str,
        frame_id: u64,
        request: &Value,
        budget: Duration,
    ) -> Result<Value, GroupCallError> {
        #[cfg(test)]
        {
            let handler = TEST_DIAL
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .clone();
            if let Some(handler) = handler {
                return handler(host_peer_id, request);
            }
        }

        let (_, handle) = self.dial.snapshot();
        let Some(handle) = handle else {
            return Err(GroupCallError::NoMesh);
        };
        let host = host_peer_id.to_owned();
        let request = request.clone();
        let work = async move {
            let now = super::now_ms().max(0) as u64;
            let mut channel = handle
                .connect_as_client(&host, now)
                .await
                .map_err(|error| GroupCallError::Unreachable(short_reason(error)))?;
            let frame = Frame {
                kind: Kind::Req,
                id: frame_id,
                payload: request,
            };
            channel
                .send_frame(&frame)
                .await
                .map_err(|error| GroupCallError::Unreachable(short_reason(error)))?;
            let answer = channel
                .recv_frame()
                .await
                .map_err(|error| GroupCallError::Unreachable(short_reason(error)))?;
            if answer.kind != Kind::Res {
                return Err(GroupCallError::Protocol(format!(
                    "the group host answered with a frame that is not a response (kind {:?}, id {})",
                    answer.kind, answer.id
                )));
            }
            parse_response(&answer.payload)
        };
        match tokio::time::timeout(budget, work).await {
            Ok(result) => result,
            Err(_) => Err(GroupCallError::Timeout),
        }
    }

    /// One heartbeat: presence only. The hub host bumps in-process; a member with a confirmed
    /// group dials its host. An auto-join candidate (host id recorded, membership not yet
    /// confirmed) is a no-op so a stale candidate never writes a stream of denied rows at the
    /// host; the next status read resolves it.
    pub(crate) async fn heartbeat(&self) -> Result<Value, GroupCallError> {
        let id = next_request_id();
        let request = request_for("heartbeat", json!({}), id);
        if let Some(response) = local_call(&request).await {
            return parse_response(&response);
        }
        let config = load_client_config(self.data).ok_or(GroupCallError::NoConfig)?;
        if config.group_name.is_none() {
            return Err(GroupCallError::NoConfig);
        }
        self.dial(&config.host_peer_id, id, &request, HEARTBEAT_BUDGET)
            .await
    }
}

/// Call one group op from the AppState's client (the page routes' one entry point).
pub(crate) async fn call_group(
    app: &AppState,
    op: &str,
    params: Value,
    budget: Duration,
) -> Result<Value, GroupCallError> {
    GroupClient::from_state(app).call(op, params, budget).await
}

/// Call one group op against an explicit host peer id (join).
pub(crate) async fn call_group_to(
    app: &AppState,
    host_peer_id: &str,
    op: &str,
    params: Value,
    budget: Duration,
) -> Result<Value, GroupCallError> {
    GroupClient::from_state(app)
        .call_to(host_peer_id, op, params, budget)
        .await
}

/// The budget one remote MCP call gets on the member → host hop.
///
/// It is the same rule the host's target dial uses ([`crate::entry::mcp::forward::call_budget`]),
/// so the two ends agree: a non-call request (`initialize`, `tools/list`, `ping`) answers quickly
/// (30 s); a `tools/call` gets the ordinary minute; `runs.*` gets 630 s, outlasting the 600 s run
/// ceiling and the page's own wait rather than cutting a healthy run short.
pub(crate) fn mcp_budget(request: &Value) -> Duration {
    crate::entry::mcp::forward::call_budget(request)
}

/// The background presence loop: one heartbeat per `interval`, forever. A failure is data for
/// the next tick, never a crash or a page state; the local machine tabs never depend on it.
async fn heartbeat_loop(data: std::path::PathBuf, dial: crate::mesh::DialSlot, interval: Duration) {
    let mut ticks = tokio::time::interval(interval);
    ticks.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    // The first interval tick is immediate: consume it so boot does not heartbeat before the
    // mesh slot has published its dial handle.
    ticks.tick().await;
    loop {
        ticks.tick().await;
        let _ = GroupClient::new(&data, &dial).heartbeat().await;
    }
}

/// Spawn the presence heartbeat on the current Tokio runtime, when there is one.
pub(crate) fn spawn_heartbeat(app: &AppState) {
    if let Ok(handle) = tokio::runtime::Handle::try_current() {
        handle.spawn(heartbeat_loop(
            app.data.clone(),
            app.group_dial.clone(),
            HEARTBEAT_INTERVAL,
        ));
    }
}

/// Spawn the heartbeat loop with an explicit interval (tests; production calls [`spawn_heartbeat`]).
#[cfg(test)]
pub(crate) fn spawn_heartbeat_with(
    data: std::path::PathBuf,
    dial: crate::mesh::DialSlot,
    interval: Duration,
) -> tokio::task::JoinHandle<()> {
    tokio::spawn(heartbeat_loop(data, dial, interval))
}

// ── Test transport seams ─────────────────────────────────────────────────────────────────────
//
// The routes and the client are exercised without a real mesh session or a real group host:
// `TEST_LOCAL` stands in for the in-process hub host and `TEST_DIAL` for the member → host dial.
// Tests that use either hold `serialize_tests()` so they do not overlap each other; production
// code compiles without any of this.

#[cfg(test)]
type LocalTestCall = std::sync::Arc<dyn Fn(&Value) -> Option<Value> + Send + Sync>;
#[cfg(test)]
type DialTestCall =
    std::sync::Arc<dyn Fn(&str, &Value) -> Result<Value, GroupCallError> + Send + Sync>;
#[cfg(test)]
static TEST_LOCAL: std::sync::Mutex<Option<LocalTestCall>> = std::sync::Mutex::new(None);
#[cfg(test)]
static TEST_DIAL: std::sync::Mutex<Option<DialTestCall>> = std::sync::Mutex::new(None);
#[cfg(test)]
static TEST_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());
#[cfg(test)]
static TEST_SEAM_DEPTH: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

/// Serialize the tests that install a transport seam (or expect none).
#[cfg(test)]
pub(crate) fn serialize_tests() -> std::sync::MutexGuard<'static, ()> {
    TEST_LOCK
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// Install the in-process local-host transport for one test.
#[cfg(test)]
pub(crate) fn set_test_local_call(handler: LocalTestCall) {
    *TEST_LOCAL
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner()) = Some(handler);
}

/// Install the member → host dial transport for one test.
#[cfg(test)]
pub(crate) fn set_test_dial(handler: DialTestCall) {
    *TEST_DIAL
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner()) = Some(handler);
}

/// Clear both test transports.
#[cfg(test)]
pub(crate) fn clear_test_transports() {
    *TEST_LOCAL
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner()) = None;
    *TEST_DIAL
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner()) = None;
}

/// One test's exclusive hold on the transport seams: cleared on entry and again on drop, so a
/// test that installs a fake host or dial cannot leak it into a sibling test.
#[cfg(test)]
pub(crate) struct TestSeam {
    _guard: std::sync::MutexGuard<'static, ()>,
}

#[cfg(test)]
impl TestSeam {
    pub(crate) fn new() -> Self {
        let guard = serialize_tests();
        clear_test_transports();
        TEST_SEAM_DEPTH.fetch_add(1, Ordering::SeqCst);
        Self { _guard: guard }
    }
}

#[cfg(test)]
impl Drop for TestSeam {
    fn drop(&mut self) {
        clear_test_transports();
        TEST_SEAM_DEPTH.fetch_sub(1, Ordering::SeqCst);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::TempDir;
    use serde_json::json;

    /// The client over a temp data dir and an empty dial slot: the member path with no mesh.
    struct TestClient {
        dir: TempDir,
        dial: crate::mesh::DialSlot,
    }

    impl TestClient {
        fn new(label: &str) -> Self {
            Self {
                dir: TempDir::new(label),
                dial: crate::mesh::DialSlot::new(),
            }
        }

        fn client(&self) -> GroupClient<'_> {
            GroupClient::new(&self.dir, &self.dial)
        }

        fn data(&self) -> &Path {
            &self.dir
        }
    }

    #[test]
    fn the_client_config_round_trips_and_is_tolerant_of_unknown_keys() {
        let dir = TempDir::new("group-client-roundtrip");
        let host = "ab".repeat(32);

        // Absent: not configured.
        assert_eq!(load_client_config(&dir), None);

        let config = GroupClientConfig {
            host_peer_id: host.clone(),
            group_name: Some("Local".to_owned()),
            role: Some("admin".to_owned()),
            local_admin: Some(true),
        };
        save_client_config(&dir, &config).expect("the config saves");
        let loaded = load_client_config(&dir).expect("the config loads");
        assert_eq!(loaded, config);

        // A document with an unknown key and a host-only auto-join candidate is readable: the
        // extra key is ignored, the missing facts stay absent.
        std::fs::write(
            dir.join(GROUP_CLIENT_FILE),
            json!({ "host_peer_id": host, "future_field": { "x": 1 } }).to_string(),
        )
        .expect("a hand-written candidate saves");
        let candidate = load_client_config(&dir).expect("the candidate loads");
        assert_eq!(candidate.host_peer_id, host);
        assert_eq!(candidate.group_name, None);
        assert_eq!(candidate.role, None);
        assert_eq!(candidate.local_admin, None);
    }

    #[test]
    fn a_corrupt_or_hostless_config_reads_as_not_configured() {
        let dir = TempDir::new("group-client-corrupt");
        for body in [
            "{not json".to_owned(),
            "[]".to_owned(),
            json!({ "host_peer_id": "" }).to_string(),
            json!({ "host_peer_id": "not-a-peer-id" }).to_string(),
            json!({ "group_name": "Local" }).to_string(),
        ] {
            std::fs::write(dir.join(GROUP_CLIENT_FILE), &body).expect("the fixture writes");
            assert!(
                load_client_config(&dir).is_none(),
                "a bad document reads as unconfigured: {body}"
            );
        }
        // An uppercase host is normalized to the wire's lowercase spelling.
        std::fs::write(
            dir.join(GROUP_CLIENT_FILE),
            json!({ "host_peer_id": "AB".repeat(32) }).to_string(),
        )
        .expect("the fixture writes");
        assert_eq!(
            load_client_config(&dir)
                .expect("the config loads")
                .host_peer_id,
            "ab".repeat(32)
        );
    }

    #[cfg(unix)]
    #[test]
    fn the_client_config_is_written_atomically_with_mode_0600() {
        use std::os::unix::fs::PermissionsExt as _;

        let dir = TempDir::new("group-client-mode");
        let config = GroupClientConfig {
            host_peer_id: "cd".repeat(32),
            ..GroupClientConfig::default()
        };
        save_client_config(&dir, &config).expect("the config saves");
        let mode = std::fs::metadata(dir.join(GROUP_CLIENT_FILE))
            .expect("the config exists")
            .permissions()
            .mode()
            & 0o777;
        assert_eq!(
            mode, 0o600,
            "the host peer id is private to the local account"
        );
        // No temp file survives a successful write.
        let leftovers: Vec<_> = std::fs::read_dir(&dir)
            .expect("the data dir lists")
            .filter_map(Result::ok)
            .filter(|entry| {
                entry
                    .file_name()
                    .to_string_lossy()
                    .starts_with(".group-client")
            })
            .collect();
        assert!(
            leftovers.is_empty(),
            "no temp file is left behind: {leftovers:?}"
        );
    }

    #[test]
    fn clearing_the_client_config_is_idempotent() {
        let dir = TempDir::new("group-client-clear");
        clear_client_config(&dir).expect("clearing a missing config is a no-op");
        save_client_config(
            &dir,
            &GroupClientConfig {
                host_peer_id: "ef".repeat(32),
                ..GroupClientConfig::default()
            },
        )
        .expect("the config saves");
        clear_client_config(&dir).expect("the config clears");
        assert_eq!(load_client_config(&dir), None);
        clear_client_config(&dir).expect("clearing twice is a no-op");
    }

    #[test]
    fn a_peer_id_is_sixty_four_hex_characters() {
        assert_eq!(normalize_peer_id(&"ab".repeat(32)), Some("ab".repeat(32)));
        assert_eq!(
            normalize_peer_id(&format!(" {} ", "AB".repeat(32))),
            Some("ab".repeat(32))
        );
        assert_eq!(normalize_peer_id(&"ab".repeat(31)), None);
        assert_eq!(normalize_peer_id(&"zz".repeat(32)), None);
        assert_eq!(normalize_peer_id(""), None);
        assert_eq!(normalize_peer_id("100.85.163.159:8443"), None);
    }

    #[test]
    fn the_request_frame_is_the_v2_group_envelope() {
        let request = request_for("status", json!({}), 7);
        assert_eq!(
            request,
            json!({ "group": { "op": "status", "params": {}, "id": 7 } })
        );
    }

    #[test]
    fn responses_parse_to_their_result_or_closed_host_error() {
        let ok = json!({ "group": { "ok": true, "op": "status", "id": 3, "result": { "joined": true } } });
        assert_eq!(parse_response(&ok).unwrap(), json!({ "joined": true }));

        let refused = json!({
            "group": {
                "ok": false, "op": "join", "id": 4,
                "error": { "code": "invalid_code", "message": "the join code is not valid" }
            }
        });
        assert_eq!(
            parse_response(&refused),
            Err(GroupCallError::Host {
                code: "invalid_code".to_owned(),
                message: "the join code is not valid".to_owned(),
            })
        );

        assert!(matches!(
            parse_response(&json!({ "id": 1, "result": {} })),
            Err(GroupCallError::Protocol(_))
        ));
        assert!(matches!(
            parse_response(&json!({ "group": { "op": "status" } })),
            Err(GroupCallError::Protocol(_))
        ));
        assert!(matches!(
            parse_response(&json!({ "group": { "ok": true } })),
            Ok(Value::Null)
        ));
        // An error with no message still carries a sentence the page can show.
        let bare =
            parse_response(&json!({ "group": { "ok": false, "error": { "code": "last_admin" } } }));
        match bare {
            Err(GroupCallError::Host { code, message }) => {
                assert_eq!(code, "last_admin");
                assert!(!message.is_empty());
            }
            other => panic!("a bare error is a host refusal: {other:?}"),
        }
    }

    #[test]
    fn the_page_mcp_budget_is_short_for_non_calls_and_long_for_runs() {
        assert_eq!(
            mcp_budget(&json!({ "jsonrpc": "2.0", "id": 1, "method": "tools/list" })),
            Duration::from_secs(30)
        );
        assert_eq!(
            mcp_budget(&json!({
                "jsonrpc": "2.0", "id": 1, "method": "tools/call",
                "params": { "name": "terminal.create", "arguments": {} }
            })),
            Duration::from_secs(60)
        );
        assert_eq!(
            mcp_budget(&json!({
                "jsonrpc": "2.0", "id": 1, "method": "tools/call",
                "params": { "name": "runs.exec", "arguments": {} }
            })),
            Duration::from_secs(630)
        );
        // The member → host budget is the host's own call-budget rule, not a second copy.
        let run = json!({
            "jsonrpc": "2.0", "id": 1, "method": "tools/call",
            "params": { "name": "runs.exec", "arguments": {} }
        });
        assert_eq!(
            mcp_budget(&run),
            crate::entry::mcp::forward::call_budget(&run)
        );
    }

    /// **THE GROUP BUDGETS ARE MEASURED-PLUS-MARGIN, AND THE PAGE WAITS ABOVE THEM.**
    ///
    /// The 2.2.0 canary measured host status RPCs at 1.4–2.1 s (84T 2080/2002/1825/1521/1556 ms,
    /// 9VH 1934/1855/1456/1511/2002 ms); the old 2 s budget timed out at the tail and flapped to
    /// cached `reachable:false`. The re-derived budgets clear that measurement, and each stays
    /// under the page's own bound so the page reads the device's named answer instead of
    /// aborting (7 s read / 10 s action in `console-page/web/src/localApi.ts`).
    #[test]
    fn the_group_budgets_clear_the_measured_rpc_and_stay_under_the_page_bounds() {
        let measured_worst = Duration::from_millis(2_080);
        assert_eq!(READ_BUDGET, Duration::from_secs(5));
        assert_eq!(ACTION_BUDGET, Duration::from_secs(8));
        assert_eq!(HEARTBEAT_BUDGET, Duration::from_secs(5));

        // Measured-plus-margin: each budget clears the measured worst case with at least 2× room
        // for a cold first read or a busy host, rather than sitting just above the measurement.
        for (name, budget) in [
            ("READ_BUDGET", READ_BUDGET),
            ("ACTION_BUDGET", ACTION_BUDGET),
            ("HEARTBEAT_BUDGET", HEARTBEAT_BUDGET),
        ] {
            assert!(
                budget >= measured_worst * 2,
                "{name} {budget:?} must keep at least 2× the measured {measured_worst:?}"
            );
        }
        assert!(
            ACTION_BUDGET > READ_BUDGET,
            "a mutating action gets more time than a read"
        );

        // The page's bounds (GROUP_READ_REQUEST_MS 7 s / GROUP_ACTION_REQUEST_MS 10 s) must stay
        // above the device's, so the device's named answer reaches the page before it aborts. If
        // either page constant changes, this test is the place that forces the hierarchy to be
        // re-checked.
        let page_read = Duration::from_secs(7);
        let page_action = Duration::from_secs(10);
        assert!(
            READ_BUDGET < page_read,
            "the page read bound {page_read:?} must stay above READ_BUDGET {READ_BUDGET:?}"
        );
        assert!(
            ACTION_BUDGET < page_action,
            "the page action bound {page_action:?} must stay above ACTION_BUDGET {ACTION_BUDGET:?}"
        );

        // A heartbeat timeout cannot outlast the interval that schedules the next one.
        assert!(
            HEARTBEAT_BUDGET < HEARTBEAT_INTERVAL,
            "HEARTBEAT_BUDGET {HEARTBEAT_BUDGET:?} must stay under HEARTBEAT_INTERVAL {HEARTBEAT_INTERVAL:?}"
        );
    }

    #[test]
    fn the_group_frame_measurement_is_the_frame_the_client_sends() {
        let params = json!({
            "device": "ab".repeat(32),
            "request": { "jsonrpc": "2.0", "id": 1, "method": "tools/call" },
            "page": true,
        });
        let id = u64::MAX;
        let frame = Frame {
            kind: Kind::Req,
            id,
            payload: request_for("mcp", params.clone(), id),
        };
        let payload_len = serde_json::to_vec(&request_for("mcp", params.clone(), id))
            .expect("the payload serializes")
            .len();
        let frame_len = group_request_frame_bytes("mcp", &params);
        assert_eq!(
            frame_len,
            serde_json::to_vec(&frame)
                .expect("the frame serializes")
                .len(),
            "the pre-dial measurement is the exact mesh frame with the widest request id"
        );
        assert!(
            frame_len > payload_len,
            "the measurement covers the whole frame, not just the payload"
        );
    }

    #[test]
    fn the_error_codes_and_messages_are_bounded_and_name_no_secret() {
        assert_eq!(GroupCallError::NoConfig.code(), "not_joined");
        assert_eq!(GroupCallError::NoMesh.code(), "host_unreachable");
        assert_eq!(GroupCallError::Timeout.code(), "host_timeout");
        assert_eq!(
            GroupCallError::Protocol("bad".to_owned()).code(),
            "group_protocol"
        );
        let long = "x".repeat(1_000);
        let unreachable = GroupCallError::Unreachable(short_reason(&long));
        assert!(
            unreachable.message().chars().count() < 250,
            "{}",
            unreachable.message()
        );
        assert!(is_unreachable(&GroupCallError::Timeout));
        assert!(is_unreachable(&GroupCallError::NoMesh));
        assert!(!is_unreachable(&GroupCallError::NoConfig));
        // A host that is up but not serving group RPC yet (boot window) or has no group backend
        // is the same bounded outage as an unreachable host, never "not joined".
        for code in ["group_disabled", "group_host_unavailable"] {
            assert!(
                is_unreachable(&GroupCallError::Host {
                    code: code.to_owned(),
                    message: "not serving group RPC".to_owned(),
                }),
                "{code}"
            );
        }
        assert!(!is_unreachable(&GroupCallError::Host {
            code: "admin_required".to_owned(),
            message: "no".to_owned()
        }));
        assert!(!is_unreachable(&GroupCallError::Host {
            code: "not_joined".to_owned(),
            message: "no".to_owned()
        }));
    }

    #[allow(clippy::await_holding_lock)]
    #[tokio::test]
    async fn heartbeat_is_a_noop_without_a_group() {
        let _epoch = crate::node::EPOCH_TEST_LOCK.lock().expect("the epoch test");
        let _serial = serialize_tests();
        clear_test_transports();
        let test = TestClient::new("group-heartbeat-noop");
        // No config and no host: heartbeat answers NoConfig without touching the mesh.
        assert_eq!(
            test.client().heartbeat().await,
            Err(GroupCallError::NoConfig)
        );

        // An auto-join candidate (host id recorded, membership not yet confirmed) is also a
        // no-op: no dial, so no stream of denied rows at the host.
        save_client_config(
            test.data(),
            &GroupClientConfig {
                host_peer_id: "12".repeat(32),
                ..GroupClientConfig::default()
            },
        )
        .expect("the candidate saves");
        assert_eq!(
            test.client().heartbeat().await,
            Err(GroupCallError::NoConfig)
        );
        clear_test_transports();
    }

    #[allow(clippy::await_holding_lock)]
    #[tokio::test]
    async fn heartbeat_dials_a_confirmed_member_and_bumps_presence() {
        let _epoch = crate::node::EPOCH_TEST_LOCK.lock().expect("the epoch test");
        let _serial = serialize_tests();
        clear_test_transports();
        let test = TestClient::new("group-heartbeat-member");
        let host = "34".repeat(32);
        save_client_config(
            test.data(),
            &GroupClientConfig {
                host_peer_id: host.clone(),
                group_name: Some("Local".to_owned()),
                role: Some("member".to_owned()),
                local_admin: Some(false),
            },
        )
        .expect("the config saves");
        let seen = std::sync::Arc::new(std::sync::Mutex::new(Vec::<Value>::new()));
        let recorded = std::sync::Arc::clone(&seen);
        set_test_dial(std::sync::Arc::new(move |peer, request| {
            assert_eq!(peer, host);
            recorded.lock().unwrap().push(request.clone());
            Ok(json!({ "ok": true }))
        }));
        let result = test
            .client()
            .heartbeat()
            .await
            .expect("the heartbeat answers");
        assert_eq!(result, json!({ "ok": true }));
        let requests = seen.lock().unwrap().clone();
        assert_eq!(requests.len(), 1);
        assert_eq!(requests[0]["group"]["op"], "heartbeat");
        clear_test_transports();
    }

    #[allow(clippy::await_holding_lock)]
    #[tokio::test]
    async fn the_heartbeat_loop_runs_while_a_host_is_installed() {
        let _epoch = crate::node::EPOCH_TEST_LOCK.lock().expect("the epoch test");
        let _serial = serialize_tests();
        clear_test_transports();
        let test = TestClient::new("group-heartbeat-loop");
        let count = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let counted = std::sync::Arc::clone(&count);
        set_test_local_call(std::sync::Arc::new(move |request| {
            if request["group"]["op"] == "heartbeat" {
                counted.fetch_add(1, Ordering::Relaxed);
            }
            Some(
                json!({ "group": { "ok": true, "op": "heartbeat", "id": 1, "result": { "ok": true } } }),
            )
        }));
        // The same loop body production spawns, over the bare client inputs.
        let handle = spawn_heartbeat_with(
            test.data().to_path_buf(),
            test.dial.clone(),
            Duration::from_millis(5),
        );
        // Wait for the observed ticks instead of assuming a fixed sleep is enough on a loaded
        // runner (a short sleep once saw only the first tick and poisoned the shared epoch lock).
        let deadline = std::time::Instant::now() + Duration::from_secs(2);
        while count.load(Ordering::Relaxed) < 2 && std::time::Instant::now() < deadline {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        handle.abort();
        let ticks = count.load(Ordering::Relaxed);
        assert!(ticks >= 2, "the loop heartbeats on its interval: {ticks}");
        clear_test_transports();
    }
}
