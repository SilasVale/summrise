//! Group read-only observation (D10/D11): the target's long-lived `observe.follow` mesh stream
//! (`Kind::Stream` frames), the caller's SSE bridge and the bounded `observe.tasks` fallback read.
//!
//! Target admission mirrors the direct MCP path: the caller is the mesh-authenticated peer, the
//! target must be this device, the caller must be a current canonical member, and the caller's
//! group/epoch must match the canonical view (a caller-carried canonical epoch proof may advance a
//! lagging target first; a bare higher epoch number is never accepted). Members only; non-members
//! are refused before any epoch reasoning.
//!
//! Every pushed event rides one `Kind::Stream` frame carrying
//! `{"observe_stream":{"v":1,"seq":n,"event":"observe.*","data":{...}}}` on the request's frame id.
//! A pre-open refusal is one `Kind::Res` frame in the hostless error envelope. The subscriber's
//! channel close stops the producer (bounded queue closed → lease ends → one `observe.stopped`
//! audit row with `scope:"group"`). With no task filter the stream also pushes read-only task
//! summaries (`observe.tasks`, `observe.task`).

use std::sync::Arc;

use serde_json::{json, Value};
use summrise_core::TaskId;
use summrise_mesh::{Channel, ChannelSendHalf, Frame, Kind};

use super::{open_lease, prepare_local, EventQueue, LeaseSpec, ObservedSession, OpenError};
use crate::group::direct_mcp::admission::parse_epoch_proof;
use crate::group::direct_mcp::{installed_backend, DirectBackend};
use crate::group::hostless::protocol;
use crate::group::hostless::HostlessError;

/// Budget for opening one follow stream (dial + first channel setup).
pub(crate) const FOLLOW_OPEN_BUDGET_MS: u64 = 10_000;
/// Budget for the one-shot `observe.tasks` fallback read.
pub(crate) const TASKS_READ_BUDGET_MS: u64 = 10_000;
/// Byte budget of the canonical epoch proof attached to a follow/tasks request.
const MAX_EPOCH_PROOF_BYTES: usize = 192 * 1024;

/// Test-only backend override (production reads the installed hostless backend).
#[cfg(test)]
static TEST_BACKEND: std::sync::Mutex<Option<Arc<dyn DirectBackend>>> = std::sync::Mutex::new(None);

fn active_backend() -> Option<Arc<dyn DirectBackend>> {
    #[cfg(test)]
    if let Some(backend) = TEST_BACKEND
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .clone()
    {
        return Some(backend);
    }
    installed_backend()
}

fn invalid(message: impl Into<String>) -> HostlessError {
    HostlessError::new("invalid_request", message)
}

fn refusal_for_open(error: OpenError) -> HostlessError {
    match error {
        OpenError::TaskUnknown => HostlessError::new("task_unknown", "no live task with that id"),
        OpenError::TaskEnded => HostlessError::new("task_ended", "the task already ended"),
        OpenError::TaskHandedOver => HostlessError::new(
            "task_handed_over",
            "the task is handed over to the operator",
        ),
        OpenError::UnknownSession => HostlessError::new(
            "observe_unknown_session",
            "no live observed session with that id belongs to the task",
        ),
        OpenError::Limit => HostlessError::new(
            "observe_limit",
            "the observation connection limit is reached",
        )
        .with_retry_after_ms(2_000),
        OpenError::AuditUnavailable => HostlessError::new(
            "audit_unavailable",
            "the observation lease could not be audited",
        ),
    }
}

/// What one admitted follow request observes.
#[derive(Debug)]
struct Admitted {
    task_id: Option<TaskId>,
    session: Option<String>,
    sessions: Vec<ObservedSession>,
    task_snapshot: Option<crate::txns::Task>,
}

/// Parse and admit one hostless observe request (follow or tasks).
///
/// Order: shape → target self → caller equals peer → member → group → epoch (with canonical
/// proof merge when supplied) → task/session membership. Fail closed at every step.
async fn admit(peer: &str, params: &Value, allow_task: bool) -> Result<Admitted, HostlessError> {
    let deps = super::installed_deps().ok_or_else(|| {
        HostlessError::new(
            "hostless_unavailable",
            "read-only group observation is not available on this device",
        )
    })?;
    let backend = active_backend().ok_or_else(|| {
        HostlessError::new(
            "hostless_unavailable",
            "this device serves no hostless group",
        )
    })?;
    let target = params
        .get("target")
        .and_then(Value::as_str)
        .ok_or_else(|| invalid("target is required"))?;
    let caller = params
        .get("caller")
        .and_then(Value::as_str)
        .ok_or_else(|| invalid("caller is required"))?;
    let group_id = params
        .get("group_id")
        .and_then(Value::as_str)
        .ok_or_else(|| invalid("group_id is required"))?;
    let claimed_epoch = params
        .get("epoch")
        .and_then(Value::as_u64)
        .ok_or_else(|| invalid("epoch is required"))?;
    let task_raw = params.get("task").and_then(Value::as_str);
    let session = params.get("session").and_then(Value::as_str);
    if task_raw.is_none() && session.is_some() {
        return Err(invalid("session requires a task"));
    }
    if !allow_task && (task_raw.is_some() || session.is_some()) {
        return Err(invalid("this operation takes no task filter"));
    }
    if caller != peer {
        return Err(HostlessError::new(
            "not_a_member",
            "the caller id does not match the authenticated mesh peer",
        ));
    }
    let mut view = backend
        .view()
        .await
        .ok_or_else(|| HostlessError::new("not_joined", "this machine has no group state"))?;
    if target != view.this_device_id {
        return Err(HostlessError::new(
            "wrong_target",
            "this device is not the requested observation target",
        ));
    }
    // Anti-oracle: a non-member is refused before any epoch/proof reasoning.
    if !view.is_member(peer) {
        return Err(HostlessError::new(
            "not_a_member",
            "only a current member may observe this device",
        ));
    }
    if group_id != view.group_id {
        return Err(HostlessError::new(
            "wrong_group",
            "the request names another group",
        ));
    }
    let proof_values: Vec<Value> = match params.get("epoch_proof") {
        Some(Value::Array(items)) => items.clone(),
        Some(_) => return Err(invalid("epoch_proof must be an array")),
        None => Vec::new(),
    };
    let proof_present = !proof_values.is_empty();
    if claimed_epoch > view.epoch || proof_present {
        if !proof_present {
            return Err(HostlessError::new(
                "stale_epoch",
                "the target is behind the caller's group epoch and no canonical proof was attached",
            ));
        }
        let records = parse_epoch_proof(&proof_values)
            .map_err(|error| HostlessError::new("stale_epoch", error.message))?;
        let strictly_increasing = records
            .windows(2)
            .all(|pair| pair[0].generation < pair[1].generation);
        if !strictly_increasing {
            return Err(HostlessError::new(
                "stale_epoch",
                "the epoch proof is not in canonical chain order",
            ));
        }
        let merged = backend
            .merge_epoch_proof(records)
            .await
            .map_err(|error| HostlessError::new("stale_epoch", error.message))?;
        view = merged;
    }
    // Admission always runs on the post-merge canonical view. A canonical proof can carry a
    // same-epoch fence (a member removal) or an epoch advance that removes the caller, so the
    // pre-merge member check above is only an anti-oracle shortcut and is never the decision.
    // This mirrors the direct-MCP path (see `group/direct_mcp/exec.rs`).
    if target != view.this_device_id {
        return Err(HostlessError::new(
            "wrong_target",
            "this device is not the requested observation target",
        ));
    }
    if !view.is_member(peer) {
        return Err(HostlessError::new(
            "not_a_member",
            "only a current member may observe this device",
        ));
    }
    if group_id != view.group_id {
        return Err(HostlessError::new(
            "wrong_group",
            "the request names another group",
        ));
    }
    if claimed_epoch != view.epoch {
        return Err(HostlessError::new(
            "stale_epoch",
            "this machine's group epoch does not match the caller's; sync and retry",
        ));
    }
    let mut admitted = Admitted {
        task_id: None,
        session: session.map(str::to_owned),
        sessions: Vec::new(),
        task_snapshot: None,
    };
    if let Some(raw_task) = task_raw {
        let Some(task_id) = TaskId::parse(raw_task) else {
            return Err(HostlessError::new("task_unknown", "no such task"));
        };
        let (task, sessions) = prepare_local(&deps, &task_id, session).map_err(refusal_for_open)?;
        admitted.task_id = Some(task_id);
        admitted.sessions = sessions;
        admitted.task_snapshot = Some(task);
    }
    Ok(admitted)
}

/// Target side: serve one `observe.follow` stream on a mesh channel. A refusal before the first
/// frame is one `Kind::Res` hostless error envelope; after admission, events ride `Kind::Stream`
/// frames until the producer ends or the subscriber's channel closes (which stops the producer).
pub(crate) async fn serve_follow(
    peer: String,
    payload: Value,
    frame_id: u64,
    send: Arc<tokio::sync::Mutex<ChannelSendHalf>>,
    mut closed: tokio::sync::watch::Receiver<bool>,
) {
    let request = match protocol::parse_request(&payload) {
        Ok(request) => request,
        Err(error) => {
            let response = Frame {
                kind: Kind::Res,
                id: frame_id,
                payload: protocol::error_envelope_for("observe.follow", 0, &error),
            };
            let _ = send.lock().await.send_frame(&response).await;
            return;
        }
    };
    let refusal = |error: HostlessError| Frame {
        kind: Kind::Res,
        id: frame_id,
        payload: protocol::error_envelope_for("observe.follow", request.id, &error),
    };
    let admitted = match admit(&peer, &request.params, true).await {
        Ok(admitted) => admitted,
        Err(error) => {
            let _ = send.lock().await.send_frame(&refusal(error)).await;
            return;
        }
    };
    let Some(deps) = super::installed_deps() else {
        let _ = send
            .lock()
            .await
            .send_frame(&refusal(HostlessError::new(
                "hostless_unavailable",
                "read-only group observation is not available on this device",
            )))
            .await;
        return;
    };
    let spec = LeaseSpec {
        scope: "group",
        source: "group",
        task_id: admitted.task_id.clone(),
        session: admitted.session.clone(),
        peer: Some(peer.clone()),
    };
    let queue = match open_lease(
        &deps,
        spec,
        admitted.sessions.clone(),
        admitted.task_snapshot.clone(),
    )
    .await
    {
        Ok(queue) => queue,
        Err(error) => {
            let _ = send
                .lock()
                .await
                .send_frame(&refusal(refusal_for_open(error)))
                .await;
            return;
        }
    };
    let mut seq = 0u64;
    loop {
        // Drain what the producer queued (bounded queue: drop-oldest + observe.lagged already
        // applied by the queue when it was full).
        while let Some((event, data)) = queue.pop_item() {
            let frame = Frame {
                kind: Kind::Stream,
                id: frame_id,
                payload: json!({
                    "observe_stream": { "v": 1, "seq": seq, "event": event, "data": data }
                }),
            };
            seq = seq.saturating_add(1);
            if send.lock().await.send_frame(&frame).await.is_err() {
                queue.close();
                return;
            }
        }
        if queue.is_closed() {
            break;
        }
        tokio::select! {
            _ = queue.wait() => {}
            _ = closed.changed() => {
                if *closed.borrow() {
                    // Subscriber closed: stop the producer (it audits observe.stopped).
                    queue.close();
                    break;
                }
            }
        }
    }
}

/// Target side: answer one unary `observe.tasks` fallback read with the read-only task summaries.
pub(crate) async fn handle_tasks_op(peer: &str, params: &Value) -> Result<Value, HostlessError> {
    admit(peer, params, false).await?;
    let deps = super::installed_deps()
        .ok_or_else(|| HostlessError::new("hostless_unavailable", "observation unavailable"))?;
    let tasks: Vec<Value> = deps
        .txns
        .tasks()
        .iter()
        .take(32)
        .map(super::remote_task_summary)
        .collect();
    Ok(json!({ "tasks": tasks }))
}

/// The caller's canonical epoch proof for one follow/tasks request (bounded by bytes).
pub(crate) fn bounded_epoch_proof(
    records: Vec<crate::group::fence::FenceRecord>,
) -> Option<Vec<Value>> {
    if records.is_empty() {
        return None;
    }
    let mut chosen: Vec<Value> = Vec::new();
    let mut bytes = 2usize;
    for record in records.iter().rev() {
        let Ok(value) = serde_json::to_value(record) else {
            break;
        };
        let Ok(encoded) = serde_json::to_vec(&value) else {
            break;
        };
        if bytes.saturating_add(encoded.len()).saturating_add(1) > MAX_EPOCH_PROOF_BYTES {
            break;
        }
        bytes += encoded.len() + 1;
        chosen.push(value);
    }
    chosen.reverse();
    if chosen.is_empty() {
        None
    } else {
        Some(chosen)
    }
}

/// Caller side: dial the target and open one follow channel. Returns the open channel; a pre-open
/// refusal arrives on it as a `Kind::Res` error envelope.
pub(crate) async fn caller_open_follow(
    target: &str,
    params: Value,
) -> Result<Channel, HostlessError> {
    let node = crate::group::hostless::installed().ok_or_else(|| {
        HostlessError::new(
            "group_observe_unavailable",
            "group observation requires a hostless group on this device",
        )
    })?;
    let id = next_request_id();
    let payload = protocol::request_envelope("observe.follow", params, id);
    node.open_stream_raw(target, payload, FOLLOW_OPEN_BUDGET_MS)
        .await
}

/// Caller side: one bounded `observe.tasks` read against the target.
pub(crate) async fn caller_read_tasks(target: &str, params: Value) -> Result<Value, HostlessError> {
    let node = crate::group::hostless::installed().ok_or_else(|| {
        HostlessError::new(
            "group_observe_unavailable",
            "group observation requires a hostless group on this device",
        )
    })?;
    let id = next_request_id();
    let payload = protocol::request_envelope("observe.tasks", params, id);
    node.call_peer_raw(target, payload, TASKS_READ_BUDGET_MS)
        .await
}

fn next_request_id() -> u64 {
    use std::sync::atomic::{AtomicU64, Ordering};
    static NEXT: AtomicU64 = AtomicU64::new(1);
    NEXT.fetch_add(1, Ordering::Relaxed)
}

/// Build the caller's follow/tasks params from the canonical view (always this device's current
/// group and epoch, with a bounded canonical proof when one can be exported).
pub(crate) async fn caller_params(
    target: &str,
    task: Option<&TaskId>,
    session: Option<&str>,
) -> Result<Value, HostlessError> {
    let backend = active_backend().ok_or_else(|| {
        HostlessError::new(
            "group_observe_unavailable",
            "group observation requires a hostless group on this device",
        )
    })?;
    let view = backend
        .view()
        .await
        .ok_or_else(|| HostlessError::new("not_joined", "this machine has no group state"))?;
    let proof = backend.epoch_proof(view.epoch).await;
    let mut params = json!({
        "target": target,
        "caller": view.this_device_id,
        "group_id": view.group_id,
        "epoch": view.epoch,
    });
    if let Some(task) = task {
        params["task"] = json!(task.as_str());
    }
    if let Some(session) = session {
        params["session"] = json!(session);
    }
    if let Some(proof) = bounded_epoch_proof(proof) {
        params["epoch_proof"] = json!(proof);
    }
    Ok(params)
}

/// The caller's pre-checks: hostless state, current membership, self-vs-target and target
/// membership (anti-oracle: a non-member target answers like an unknown device).
pub(crate) async fn caller_checks(target: &str) -> Result<(), HostlessError> {
    let backend = active_backend().ok_or_else(|| {
        HostlessError::new(
            "group_observe_unavailable",
            "group observation requires a hostless group on this device",
        )
    })?;
    let view = backend
        .view()
        .await
        .ok_or_else(|| HostlessError::new("not_joined", "this machine has no group state"))?;
    if !view.is_member(&view.this_device_id) {
        return Err(HostlessError::new(
            "not_a_member",
            "this machine is not a current member of its group",
        ));
    }
    if target == view.this_device_id {
        return Err(HostlessError::new(
            "invalid_request",
            "use /api/local/observe for this device",
        ));
    }
    if !view.is_member(target) {
        return Err(HostlessError::new(
            "unknown_device",
            "no such member is reachable in this group",
        ));
    }
    Ok(())
}

/// Translate one target error into a caller JSON response (used by the fallback read).
pub(crate) fn error_response(error: &HostlessError) -> axum::response::Response {
    use axum::http::{header, HeaderValue, StatusCode};
    use axum::response::IntoResponse;
    let status = match error.code.as_str() {
        "invalid_request" | "wrong_target" | "wrong_group" => StatusCode::BAD_REQUEST,
        "not_a_member" => StatusCode::FORBIDDEN,
        "unknown_device" | "task_unknown" | "observe_unknown_session" => StatusCode::NOT_FOUND,
        "stale_epoch" | "task_ended" | "task_handed_over" => StatusCode::CONFLICT,
        "not_joined" | "group_observe_unavailable" | "hostless_unavailable" => {
            StatusCode::SERVICE_UNAVAILABLE
        }
        "observe_limit" => StatusCode::SERVICE_UNAVAILABLE,
        "timeout" => StatusCode::GATEWAY_TIMEOUT,
        _ => StatusCode::SERVICE_UNAVAILABLE,
    };
    let mut response = (
        status,
        axum::Json(json!({ "error": error.code, "message": error.message })),
    )
        .into_response();
    if matches!(
        error.code.as_str(),
        "observe_limit" | "timeout" | "unreachable" | "no_peer_route"
    ) {
        response
            .headers_mut()
            .insert(header::RETRY_AFTER, HeaderValue::from_static("2"));
    }
    response
}

/// Bridge one caller-side follow channel to the page's SSE queue. A channel close or error without
/// a target `observe.end` becomes a terminal `observe.end` (never a silent reconnect loop).
pub(crate) async fn bridge_channel(
    mut channel: Channel,
    queue: Arc<EventQueue>,
    task_id: Option<TaskId>,
) {
    let end = |reason: &str| json!({ "reason": reason, "task_id": task_id.as_ref().map(|id| id.as_str()) });
    let mut saw_end = false;
    let mut saw_ready = false;
    loop {
        if queue.is_closed() {
            return;
        }
        let frame = tokio::select! {
            frame = channel.recv_frame() => frame,
            _ = queue.wait_closed() => return,
        };
        let frame = match frame {
            Ok(frame) => frame,
            Err(_) => {
                if !saw_end {
                    queue.push_event(
                        "observe.end",
                        end(if saw_ready {
                            "stream_closed"
                        } else {
                            "target_unreachable"
                        }),
                    );
                }
                break;
            }
        };
        match frame.kind {
            Kind::Stream => {
                let Some(observe) = frame.payload.get("observe_stream") else {
                    continue;
                };
                let event = observe.get("event").and_then(Value::as_str).unwrap_or("");
                if event.is_empty() {
                    continue;
                }
                let data = observe.get("data").cloned().unwrap_or(Value::Null);
                if event == "observe.ready" {
                    saw_ready = true;
                }
                if event == "observe.end" {
                    saw_end = true;
                }
                queue.push_event(event, data);
            }
            Kind::Res => {
                let inner = frame.payload.get(protocol::HOSTLESS_KEY);
                let error = inner.and_then(|value| value.get("error"));
                let code = error
                    .and_then(|value| value.get("code"))
                    .and_then(Value::as_str)
                    .unwrap_or("refused");
                let message = error
                    .and_then(|value| value.get("message"))
                    .and_then(Value::as_str)
                    .unwrap_or("");
                let mut data = end(code);
                if !message.is_empty() {
                    data["message"] = json!(message);
                }
                queue.push_event("observe.end", data);
                break;
            }
            _ => {}
        }
    }
    queue.close();
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;

    use axum::body::Body;
    use axum::http::{header, Request};
    use axum::Router;
    use serde_json::json;

    use crate::group::direct_mcp::audit::GroupAuditStore;
    use crate::group::direct_mcp::frame::PageGrant;
    use std::time::Duration;

    use crate::group::direct_mcp::{DirectBackend, DirectError, DirectFuture, DirectStateView};
    use crate::group::fence;
    use crate::http::tests::{fixture, send, token_hex};

    const TARGET: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
    const MEMBER: &str = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";
    const OUTSIDER: &str = "cccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccc";

    struct FakeBackend {
        view: Mutex<DirectStateView>,
        merge_ok: Mutex<bool>,
        epoch_after_merge: Mutex<Option<u64>>,
        members_after_merge: Mutex<Option<Vec<String>>>,
        audit: Arc<GroupAuditStore>,
    }

    impl DirectBackend for FakeBackend {
        fn view(&self) -> DirectFuture<'_, Option<DirectStateView>> {
            Box::pin(async move { Some(self.view.lock().unwrap().clone()) })
        }

        fn merge_epoch_proof<'a>(
            &'a self,
            _proof: Vec<fence::FenceRecord>,
        ) -> DirectFuture<'a, Result<DirectStateView, DirectError>> {
            Box::pin(async move {
                if !*self.merge_ok.lock().unwrap() {
                    return Err(DirectError::new(
                        "stale_epoch",
                        "the test target refused the proof",
                    ));
                }
                let mut view = self.view.lock().unwrap();
                if let Some(members) = self.members_after_merge.lock().unwrap().clone() {
                    view.snapshot.members = members;
                }
                if let Some(epoch) = *self.epoch_after_merge.lock().unwrap() {
                    view.epoch = epoch;
                    view.snapshot.epoch = epoch;
                }
                view.generation += 1;
                Ok(view.clone())
            })
        }

        fn call_peer<'a>(
            &'a self,
            _peer: &'a str,
            _op: &'a str,
            _params: Value,
            _budget: Duration,
        ) -> DirectFuture<'a, Result<Value, DirectError>> {
            Box::pin(async {
                Err(DirectError::transport(
                    "unreachable",
                    "the unit test has no peer",
                    None,
                ))
            })
        }

        fn sign_page_grant(&self, _grant: &mut PageGrant) -> Result<(), DirectError> {
            Err(DirectError::new("unavailable", "not used"))
        }

        fn audit(&self) -> Arc<GroupAuditStore> {
            Arc::clone(&self.audit)
        }

        fn now_ms(&self) -> u64 {
            crate::http::now_ms().max(0) as u64
        }
    }

    fn view(epoch: u64, members: &[&str]) -> DirectStateView {
        DirectStateView {
            this_device_id: TARGET.to_owned(),
            group_id: "group-observe-unit".to_owned(),
            genesis_id: "genesis-1".to_owned(),
            fence_id: "fence-1".to_owned(),
            generation: 1,
            epoch,
            snapshot: fence::Snapshot {
                name: "Observe group".to_owned(),
                members: members.iter().map(|member| (*member).to_owned()).collect(),
                admins: vec![TARGET.to_owned()],
                epoch,
                anchor_pubkey: "dddddddddddddddddddddddddddddddddddddddddddddddddddddddddddddddd"
                    .to_owned(),
                policy: fence::GroupPolicy::default(),
                tokens: Vec::new(),
                revocations: Vec::new(),
            },
            admin_conflict: false,
            member_names: std::collections::BTreeMap::new(),
        }
    }

    fn post_json(uri: &str, body: Value) -> Request<Body> {
        Request::builder()
            .method("POST")
            .uri(uri)
            .header(header::CONTENT_TYPE, "application/json")
            .header("sec-fetch-site", "same-origin")
            .body(Body::from(body.to_string()))
            .expect("request builds")
    }

    async fn mcp_call(app: &Router, name: &str, arguments: Value) -> Value {
        let answer = send(
            app.clone(),
            post_json(
                "/api/local/mcp",
                json!({
                    "jsonrpc": "2.0", "id": 1, "method": "tools/call",
                    "params": { "name": name, "arguments": arguments }
                }),
            ),
        )
        .await
        .1;
        serde_json::from_str(
            answer["result"]["content"][0]["text"]
                .as_str()
                .expect("text"),
        )
        .expect("json")
    }

    struct Guard;
    impl Drop for Guard {
        fn drop(&mut self) {
            crate::observe::TEST_DEPS.lock().unwrap().take();
            TEST_BACKEND.lock().unwrap().take();
        }
    }

    /// Install the fixture router's observation deps (thread-local capture) and a fake hostless
    /// backend for the target's admission checks; answers the app and the task id.
    async fn setup(label: &str) -> (Router, String, Guard) {
        let (app, task_id, guard, _backend) = setup_backend(label).await;
        (app, task_id, guard)
    }

    async fn setup_backend(label: &str) -> (Router, String, Guard, Arc<FakeBackend>) {
        let fixture = fixture(label, Some(&token_hex()));
        fixture
            .store
            .save(&fixture.store.initial())
            .expect("state saves");
        let app = fixture.app();
        let deps = crate::http::PANEL_TEST_OBSERVE
            .with(|slot| slot.borrow().clone())
            .expect("the router captured its observation deps");
        *crate::observe::TEST_DEPS.lock().unwrap() = Some(deps);
        let fake = Arc::new(FakeBackend {
            view: Mutex::new(view(3, &[TARGET, MEMBER])),
            merge_ok: Mutex::new(false),
            epoch_after_merge: Mutex::new(None),
            members_after_merge: Mutex::new(None),
            audit: Arc::new(GroupAuditStore::new(&fixture.config.data)),
        });
        let installed: Arc<dyn DirectBackend> = fake.clone();
        *TEST_BACKEND.lock().unwrap() = Some(installed);
        let begun = mcp_call(
            &app,
            "task.begin",
            json!({ "title": "Remote observe task" }),
        )
        .await;
        let task_id = begun["task_id"].as_str().expect("task id").to_owned();
        (app, task_id, Guard, fake)
    }

    fn params(epoch: u64, task: Option<&str>) -> Value {
        let mut params = json!({
            "target": TARGET,
            "caller": MEMBER,
            "group_id": "group-observe-unit",
            "epoch": epoch,
        });
        if let Some(task) = task {
            params["task"] = json!(task);
        }
        params
    }

    /// The observe tests share process-wide test hooks (`TEST_DEPS`, `TEST_BACKEND`), so they must
    /// not install and clear each other's fixture concurrently.
    static TEST_LOCK: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

    #[tokio::test]
    async fn admission_refuses_non_member_stale_epoch_wrong_target_and_admits_member() {
        let _serial = TEST_LOCK.lock().await;
        let (_app, task_id, _guard) = setup("observe-group-admission").await;

        // A current member at the canonical epoch is admitted (discovery and task filters).
        assert!(admit(MEMBER, &params(3, None), true).await.is_ok());
        let admitted = admit(MEMBER, &params(3, Some(&task_id)), true)
            .await
            .expect("member admitted for the task");
        assert_eq!(
            admitted.task_id.as_ref().map(|id| id.as_str()),
            Some(task_id.as_str())
        );
        // The task has no sessions yet; ready carries an empty session list, never another task.
        assert!(admitted.sessions.is_empty());

        // Anti-spoof: the caller id must equal the authenticated mesh peer.
        let mut spoof = params(3, None);
        spoof["caller"] = json!(OUTSIDER);
        assert_eq!(
            admit(MEMBER, &spoof, true).await.unwrap_err().code,
            "not_a_member"
        );
        // Target self only.
        let mut wrong_target = params(3, None);
        wrong_target["target"] = json!(MEMBER);
        assert_eq!(
            admit(MEMBER, &wrong_target, true).await.unwrap_err().code,
            "wrong_target"
        );
        // Non-members are refused before epoch reasoning (even with a higher claimed epoch).
        assert_eq!(
            admit(OUTSIDER, &params(3, None), true)
                .await
                .unwrap_err()
                .code,
            "not_a_member"
        );
        let mut outsider_epoch = params(9, None);
        outsider_epoch["caller"] = json!(OUTSIDER);
        assert_eq!(
            admit(OUTSIDER, &outsider_epoch, true)
                .await
                .unwrap_err()
                .code,
            "not_a_member"
        );
        // Wrong group / wrong epoch directions.
        let mut wrong_group = params(3, None);
        wrong_group["group_id"] = json!("other-group");
        assert_eq!(
            admit(MEMBER, &wrong_group, true).await.unwrap_err().code,
            "wrong_group"
        );
        assert_eq!(
            admit(MEMBER, &params(4, None), true)
                .await
                .unwrap_err()
                .code,
            "stale_epoch"
        );
        assert_eq!(
            admit(MEMBER, &params(2, None), true)
                .await
                .unwrap_err()
                .code,
            "stale_epoch"
        );
        // A higher epoch without a canonical proof is refused; a malformed proof too.
        let mut bad_proof = params(4, None);
        bad_proof["epoch_proof"] = json!([{ "not": "a record" }]);
        assert_eq!(
            admit(MEMBER, &bad_proof, true).await.unwrap_err().code,
            "stale_epoch"
        );
        // Unknown task and taskless session are closed refusals.
        let unknown = {
            let mut parts: Vec<String> = task_id.rsplitn(2, '-').map(str::to_owned).collect();
            parts[0] = "999".to_owned();
            parts.reverse();
            parts.join("-")
        };
        assert_eq!(
            admit(MEMBER, &params(3, Some(&unknown)), true)
                .await
                .unwrap_err()
                .code,
            "task_unknown"
        );
        let mut session_only = params(3, None);
        session_only["session"] = json!("session-1");
        assert_eq!(
            admit(MEMBER, &session_only, true).await.unwrap_err().code,
            "invalid_request"
        );
    }

    #[tokio::test]
    async fn tasks_op_returns_read_only_summaries_and_caller_checks_hold() {
        let _serial = TEST_LOCK.lock().await;
        let (_app, task_id, _guard) = setup("observe-group-tasks").await;

        // Caller pre-checks: self target, unknown/non-member target, member target.
        assert_eq!(
            caller_checks(TARGET).await.unwrap_err().code,
            "invalid_request"
        );
        assert_eq!(
            caller_checks(OUTSIDER).await.unwrap_err().code,
            "unknown_device"
        );
        assert!(caller_checks(MEMBER).await.is_ok());

        // The fallback read is member-admitted and returns read-only summaries.
        let result = handle_tasks_op(MEMBER, &params(3, None))
            .await
            .expect("member reads task summaries");
        let tasks = result["tasks"].as_array().expect("tasks array");
        let summary = tasks
            .iter()
            .find(|task| task["task_id"] == json!(task_id))
            .expect("the fixture task is listed");
        for field in [
            "task_id",
            "title",
            "state",
            "plan",
            "paused",
            "ai_detached",
            "calls",
            "failures",
            "refusals",
            "approvals",
            "sessions",
            "started_at_ms",
            "updated_at_ms",
        ] {
            assert!(
                summary.get(field).is_some(),
                "summary field {field}: {summary}"
            );
        }
        assert_eq!(summary["title"], "Remote observe task");
        assert_eq!(summary["state"], "running");
        for private in [
            "holder",
            "holder_id",
            "holder_kind",
            "client",
            "client_name",
            "handed_to",
            "credential",
        ] {
            assert!(
                summary.get(private).is_none(),
                "no foreign holder detail {private}: {summary}"
            );
        }
        // Non-members cannot read the summaries.
        let mut outsider = params(3, None);
        outsider["caller"] = json!(OUTSIDER);
        assert_eq!(
            handle_tasks_op(OUTSIDER, &outsider).await.unwrap_err().code,
            "not_a_member"
        );
        // The tasks op takes no task filter.
        let mut filtered = params(3, Some(&task_id));
        filtered["caller"] = json!(MEMBER);
        assert_eq!(
            handle_tasks_op(MEMBER, &filtered).await.unwrap_err().code,
            "invalid_request"
        );
    }

    fn proof_record(generation: u64, epoch: u64, members: &[&str]) -> Value {
        let record = fence::FenceRecord {
            v: 1,
            kind: fence::FenceKind::Fence,
            group_id: "group-observe-unit".to_owned(),
            generation,
            prev_fence: Some("f".repeat(64)),
            reason: fence::FenceReason::AdminRemove,
            as_of_ms: 1,
            genesis_nonce: None,
            snapshot: view(epoch, members).snapshot,
            ops: Vec::new(),
            signatures: Vec::new(),
            admin_acceptances: Vec::new(),
            member_acceptances: Vec::new(),
            anchor_sig: None,
            id: "f".repeat(64),
        };
        serde_json::to_value(record).expect("a fence record serializes")
    }

    fn proof_params(epoch: u64, proof: Value) -> Value {
        let mut params = params(epoch, None);
        params["epoch_proof"] = proof;
        params
    }

    #[tokio::test]
    async fn removed_member_is_refused_on_the_post_merge_view_for_follow_and_tasks() {
        let _serial = TEST_LOCK.lock().await;
        let (_app, _task_id, _guard, backend) = setup_backend("observe-group-removal").await;
        // Each case starts from the same pre-merge view: epoch 3 with MEMBER present. The fake
        // merge then applies only what the case configures, so a removed member is still on the
        // pre-merge view when the proof arrives and only the post-merge recheck can refuse them.
        let reset = |members_after: Option<Vec<String>>, epoch_after: Option<u64>| {
            *backend.view.lock().unwrap() = view(3, &[TARGET, MEMBER]);
            *backend.merge_ok.lock().unwrap() = true;
            *backend.epoch_after_merge.lock().unwrap() = epoch_after;
            *backend.members_after_merge.lock().unwrap() = members_after;
        };

        // A same-epoch canonical removal: the pre-merge view lists MEMBER, the post-merge view
        // does not. Both operations must decide membership on the merged canonical view.
        reset(Some(vec![TARGET.to_owned()]), None);
        let same_epoch = proof_params(3, json!([proof_record(2, 3, &[TARGET, MEMBER])]));
        assert_eq!(
            admit(MEMBER, &same_epoch, true).await.unwrap_err().code,
            "not_a_member"
        );
        reset(Some(vec![TARGET.to_owned()]), None);
        assert_eq!(
            handle_tasks_op(MEMBER, &same_epoch).await.unwrap_err().code,
            "not_a_member"
        );

        // An epoch-advance proof that also removes the caller is refused the same way.
        reset(Some(vec![TARGET.to_owned()]), Some(4));
        let advance = proof_params(4, json!([proof_record(2, 4, &[TARGET])]));
        assert_eq!(
            admit(MEMBER, &advance, true).await.unwrap_err().code,
            "not_a_member"
        );
        reset(Some(vec![TARGET.to_owned()]), Some(4));
        assert_eq!(
            handle_tasks_op(MEMBER, &advance).await.unwrap_err().code,
            "not_a_member"
        );

        // A current member carried into the merged view is still admitted on an epoch advance
        // for both the follow stream and the tasks fallback.
        reset(None, Some(4));
        let keep_member = proof_params(4, json!([proof_record(2, 4, &[TARGET, MEMBER])]));
        assert!(admit(MEMBER, &keep_member, true).await.is_ok());
        reset(None, Some(4));
        let tasks = handle_tasks_op(MEMBER, &keep_member)
            .await
            .expect("a current member reads after a valid epoch advance");
        assert!(tasks["tasks"].is_array());
    }
}
