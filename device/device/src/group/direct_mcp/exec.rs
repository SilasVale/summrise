//! The target hook: admission, local execution (no second hop), structured timeout and audit.
//!
//! Slice 2 dispatches `mcp.call` and `audit.read` to the installed hooks with the authenticated
//! mesh peer. [`DirectTarget::mcp_call`] runs the whole target side: parse the closed frame,
//! resolve the canonical view (merging a verifiable epoch proof when the caller is ahead),
//! admit, execute through the device's existing MCP server under the verified holder context,
//! write the authoritative target audit row, and return the JSON-RPC response. It never dials a
//! peer and never forwards the frame.

use std::sync::Arc;
use std::time::{Duration, Instant};

use serde_json::{json, Value};

use super::admission::{
    admit_membership, admit_target, parse_epoch_proof, AdmissionContext, AdmittedCall,
};
use super::audit::{
    diagnostics_from_response, json_content_object, token_display_name, CallDiagnostics,
    GroupAuditRow, RowFacts, RowRole,
};
use super::frame::{parse_call_params, DirectCallParams, ReplayCache};
use super::{DirectBackend, DirectError, DirectFuture, DirectHold, DirectStateView};
use crate::mcp::{ClientHint, TaskCapture};
use crate::remote::{CallControl, CancelReason};

/// Bounded window a deadline-expired call gets to write its audit end row after cancellation.
const CANCEL_AUDIT_GRACE: Duration = Duration::from_millis(600);

/// The most live page-grant nonces one target retains (bounded; fail closed at the cap).
pub const REPLAY_CACHE_CAP: usize = 4096;
/// The largest execution deadline the target will honor (O10 long class + margin).
pub const MAX_EXEC_DEADLINE_MS: u64 = 650_000;
/// Per-peer `mcp.call` budget (frames per minute): bounds proof/parse/Ed25519 work a hostile or
/// broken member can force on a target even before admission (review R5).
pub const MAX_CALLS_PER_MIN: usize = 240;
/// Per-peer epoch-proof merges per minute (review R5/R7). Only proofs that can change the target's
/// canonical state reach this budget: a proof already at the target's head, or older than the
/// target's epoch, is skipped before it. Effective merges count; a rejected merge attempt also
/// stays counted (it reached the ledger and did verification work); an accepted merge that leaves
/// canonical state unchanged is refunded. No-op proofs never consume the budget.
pub const MAX_PROOF_MERGES_PER_MIN: usize = 30;
/// Per-peer `audit.read` requests per minute (review R9).
pub const MAX_AUDIT_READS_PER_MIN: usize = 60;

/// A tiny fixed-window per-peer limiter (bounded key set, no unbounded growth).
struct PeerRateLimit {
    limit: usize,
    window_ms: u64,
    hits: std::sync::Mutex<std::collections::HashMap<String, std::collections::VecDeque<u64>>>,
}

impl PeerRateLimit {
    fn new(limit: usize, window_ms: u64) -> Self {
        Self {
            limit,
            window_ms,
            hits: std::sync::Mutex::new(std::collections::HashMap::new()),
        }
    }

    /// Record one hit for `peer` at `now_ms`; false when the window is exhausted.
    fn allow(&self, peer: &str, now_ms: u64) -> bool {
        let mut hits = self.hits.lock().unwrap();
        if hits.len() > 4096 {
            hits.clear();
        }
        let queue = hits.entry(peer.to_owned()).or_default();
        while let Some(front) = queue.front() {
            if now_ms.saturating_sub(*front) >= self.window_ms {
                queue.pop_front();
            } else {
                break;
            }
        }
        if queue.len() >= self.limit {
            return false;
        }
        queue.push_back(now_ms);
        true
    }

    /// Undo the most recent hit for `peer`. Used when an accepted proof merge leaves canonical
    /// state unchanged, so an ineffective merge never consumes the budget (review R7). Under
    /// concurrent calls this can release another in-flight merge's slot, which is a bounded
    /// approximation, not a bypass: the target's action lock still serialises merges and
    /// `call_limit` bounds total frames.
    fn release(&self, peer: &str) {
        let mut hits = self.hits.lock().unwrap();
        if let Some(queue) = hits.get_mut(peer) {
            queue.pop_back();
        }
    }
}

/// What one local execution answered.
pub struct ExecOutcome {
    pub response: Value,
    /// Best-effort session id extracted from the request/response (audit only).
    pub session_id: Option<String>,
    /// Best-effort transaction id extracted from the request/response (audit only).
    pub txn_id: Option<String>,
    /// `"ok"`, `"error"` (JSON-RPC / tool error) or `"timeout"`.
    pub outcome: &'static str,
    /// A closed refusal kind when the execution timed out or was cancelled.
    pub refusal: Option<String>,
    /// Bounded display/diagnostic facts extracted from the response (`runs.exec` run id, exit
    /// code, closed error kind). Empty for a transport failure or an answer with none.
    pub diagnostics: CallDiagnostics,
    /// The task this call actually resolved (explicit, inherited, current, auto-created for the
    /// call, or the one `task.begin` minted), exposed for the target's authoritative row (A4).
    pub task_id: Option<String>,
}

/// The local execution seam. Production is [`DeviceServerExecutor`] over the device's existing
/// MCP server; tests inject a deterministic recorder.
pub trait DirectExecutor: Send + Sync {
    fn execute<'a>(&'a self, call: &'a AdmittedCall) -> DirectFuture<'a, ExecOutcome>;

    /// [`DirectExecutor::execute`] with the call's cancellation control: a mesh channel close
    /// cancels through it, so the in-flight tool stops and its audit row ends `cancelled`. Test
    /// recorders keep implementing only `execute`.
    fn execute_controlled<'a>(
        &'a self,
        call: &'a AdmittedCall,
        _control: Option<CallControl>,
    ) -> DirectFuture<'a, ExecOutcome> {
        self.execute(call)
    }
}

/// The production executor: one call into the device's existing MCP server, no network hop.
pub struct DeviceServerExecutor {
    server: Arc<crate::mcp::DeviceServer>,
}

impl DeviceServerExecutor {
    pub fn new(server: Arc<crate::mcp::DeviceServer>) -> Self {
        Self { server }
    }
}

impl DirectExecutor for DeviceServerExecutor {
    fn execute<'a>(&'a self, call: &'a AdmittedCall) -> DirectFuture<'a, ExecOutcome> {
        self.execute_controlled(call, None)
    }

    fn execute_controlled<'a>(
        &'a self,
        call: &'a AdmittedCall,
        control: Option<CallControl>,
    ) -> DirectFuture<'a, ExecOutcome> {
        Box::pin(async move {
            // First cut (design §5): the verified holder identity is passed as the execution
            // context's token id plus exact tool scope, destructive consent and mesh arrival.
            // Holder-o9 maps `page:<caller>:<holder>` / `token:<id>:<caller>` onto first-class
            // holder kinds; the frame/grant/holder derivation does not change.
            let token_id = call.hold.execution_token_id();
            let caller = crate::mcp::Caller::Console {
                token_id: &token_id,
                scopes: &call.scope,
                allow_destructive: call.allow_destructive,
                arrival: crate::mcp::Arrival::Mesh,
                trace: Some(&call.trace),
            };
            let watched = control.clone();
            let capture = TaskCapture::new();
            let mut response = self
                .server
                .handle_controlled_capturing(&call.request, caller, control, capture.clone())
                .await;
            if let Some(patterns) = &call.tool_list_filter {
                filter_tools_list(&mut response, patterns);
            }
            // A cancelled call answers a structured tool error; the target row names the
            // cancellation (`cancelled` / `timeout`) from the control's first reason.
            let cancellation = watched.as_ref().and_then(CallControl::reason);
            let (outcome, refusal) = match cancellation {
                Some(reason) => {
                    let refusal = match reason {
                        CancelReason::Deadline => "timeout",
                        other => other.cause(),
                    };
                    (reason.code(), Some(refusal.to_owned()))
                }
                None => (response_outcome(&response), None),
            };
            let (session_id, txn_id) = extract_ids(&response, call);
            let mut diagnostics = diagnostics_from_response(call.tool.as_deref(), &response);
            if let Some(refusal) = refusal.as_deref() {
                if diagnostics.error_kind.is_none() {
                    diagnostics.error_kind = Some(if refusal == "timeout" {
                        "timeout".to_owned()
                    } else {
                        "cancelled".to_owned()
                    });
                }
            }
            ExecOutcome {
                response,
                session_id,
                txn_id,
                outcome,
                refusal,
                diagnostics,
                task_id: capture.get().map(|task| task.as_str().to_owned()),
            }
        })
    }
}

fn response_outcome(response: &Value) -> &'static str {
    if response.get("error").is_some() {
        return "error";
    }
    if response.pointer("/result/isError").and_then(Value::as_bool) == Some(true) {
        return "error";
    }
    "ok"
}

/// Aborts the external→internal cancellation bridge when the call ends, so a finished call
/// leaves no lingering task or watch sender behind.
struct BridgeGuard(tokio::task::JoinHandle<()>);

impl Drop for BridgeGuard {
    fn drop(&mut self) {
        self.0.abort();
    }
}

fn bounded_id(value: Option<&Value>) -> Option<String> {
    value
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|text| !text.is_empty() && text.chars().count() <= 128)
        .map(str::to_owned)
}

fn ids_from_object(
    tool: Option<&str>,
    object: &serde_json::Map<String, Value>,
) -> (Option<String>, Option<String>) {
    let mut session = bounded_id(object.get("session"))
        .or_else(|| bounded_id(object.get("session_id")))
        .or_else(|| bounded_id(object.get("sessionId")));
    // `terminal.create` answers `{"id": <session id>, "kind", "shell"}`: its `id` is the session.
    if session.is_none() && tool == Some("terminal.create") {
        session = bounded_id(object.get("id"));
    }
    let txn = bounded_id(object.get("txn"))
        .or_else(|| bounded_id(object.get("txn_id")))
        .or_else(|| bounded_id(object.get("txnId")));
    (session, txn)
}

fn extract_ids(response: &Value, call: &AdmittedCall) -> (Option<String>, Option<String>) {
    let mut session = call.session_hint.clone();
    let mut txn = call.txn_hint.clone();
    if session.is_some() && txn.is_some() {
        return (session, txn);
    }
    if let Some(object) = response
        .pointer("/result/structuredContent")
        .and_then(Value::as_object)
    {
        let (found_session, found_txn) = ids_from_object(call.tool.as_deref(), object);
        if session.is_none() {
            session = found_session;
        }
        if txn.is_none() {
            txn = found_txn;
        }
    }
    if (session.is_none() || txn.is_none()) && !matches!(call.tool.as_deref(), Some("runs.exec")) {
        if let Some(object) = json_content_object(response) {
            let (found_session, found_txn) = ids_from_object(call.tool.as_deref(), &object);
            if session.is_none() {
                session = found_session;
            }
            if txn.is_none() {
                txn = found_txn;
            }
        }
    }
    (session, txn)
}

/// Filter a fleet-token `tools/list` answer to the token's own allowlist (same rule the old
/// aggregate applied); exact names and patterns both use the core's `permits`.
fn filter_tools_list(response: &mut Value, patterns: &[String]) {
    if let Some(tools) = response
        .pointer_mut("/result/tools")
        .and_then(Value::as_array_mut)
    {
        tools.retain(|tool| {
            tool.get("name")
                .and_then(Value::as_str)
                .map(|name| summrise_core::auth::permits(patterns, name))
                .unwrap_or(false)
        });
    }
}

/// The execution deadline the target honors: `min(caller deadline, the request class budget)`
/// (review R11). The class budget is the O10 `dial_wait` minus the same one-second margin the
/// caller uses, so a caller cannot extend past the class ceiling and a shorter caller deadline
/// is always respected; `MAX_EXEC_DEADLINE_MS` is the absolute bound.
/// A direction-aware `stale_epoch` for proof/epoch refusals (review R5): `parsed_epoch` is the
/// caller's claim and `target_epoch` this target's canonical epoch. When the caller is ahead the
/// target must sync/retry; otherwise the caller must sync.
fn proof_direction(parsed_epoch: u64, target_epoch: u64, why: &str) -> DirectError {
    if parsed_epoch > target_epoch {
        DirectError::new(
            "stale_epoch",
            format!("{why}; sync or refresh the target machine and retry"),
        )
        .with_cause("target_behind")
    } else {
        DirectError::new(
            "stale_epoch",
            format!("{why}; sync this device's group state and retry"),
        )
        .with_cause("caller_behind")
    }
}

fn deadline_ms_for(call: &DirectCallParams) -> u64 {
    let class_ms = (crate::entry::mcp::forward::dial_wait(&call.request).as_millis() as u64)
        .saturating_sub(1_000)
        .clamp(1_000, MAX_EXEC_DEADLINE_MS);
    match call.deadline_ms {
        Some(ms) => ms.clamp(1, class_ms),
        None => class_ms,
    }
}

/// The absolute Unix-millisecond deadline a target-side [`CallControl`] observes.
///
/// [`deadline_ms_for`] returns the remaining execution budget in milliseconds, while
/// `CallControl::deadline_passed` compares against absolute wall-clock milliseconds. Passing the
/// budget itself made every direct call look already expired: `runs.exec` refused before its
/// command started, and approval-gated calls could not reserve a TTL long enough to ask the page.
fn call_control(now_ms: u64, budget_ms: u64) -> CallControl {
    CallControl::new(now_ms.saturating_add(budget_ms))
}

/// The installed target hook handler: one `mcp.call` frame in, one JSON-RPC body or closed
/// refusal out. `peer` is the authenticated mesh caller device id.
/// Leave room for the mesh frame and hostless envelope around a target answer. An answer whose
/// serialized JSON-RPC response is over this is replaced by a compact `answer_too_large` tool
/// error **before** it crosses the mesh, so a remote caller gets the structured refusal instead
/// of a silently dropped frame and a gateway timeout.
const TARGET_ANSWER_BUDGET_BYTES: usize =
    summrise_mesh::frame::MAX_FRAME_BYTES.saturating_sub(32 * 1024);

pub struct DirectTarget {
    backend: Arc<dyn DirectBackend>,
    executor: Arc<dyn DirectExecutor>,
    replay: ReplayCache,
    call_limit: PeerRateLimit,
    proof_limit: PeerRateLimit,
    audit_limit: PeerRateLimit,
}

impl DirectTarget {
    pub fn new(backend: Arc<dyn DirectBackend>, executor: Arc<dyn DirectExecutor>) -> Self {
        Self {
            backend,
            executor,
            replay: ReplayCache::new(REPLAY_CACHE_CAP),
            call_limit: PeerRateLimit::new(MAX_CALLS_PER_MIN, 60_000),
            proof_limit: PeerRateLimit::new(MAX_PROOF_MERGES_PER_MIN, 60_000),
            audit_limit: PeerRateLimit::new(MAX_AUDIT_READS_PER_MIN, 60_000),
        }
    }

    /// Handle one `mcp.call` frame as the target.
    pub async fn mcp_call(&self, peer: &str, params: &Value) -> Result<Value, DirectError> {
        self.mcp_call_controlled(peer, params, None).await
    }

    /// [`DirectTarget::mcp_call`] with the mesh channel's caller-disconnect control: cancelling
    /// `external` cancels this call's own deadline-aware control, so an in-flight tool stops
    /// (bounded) and its audit end row is `cancelled`.
    pub async fn mcp_call_controlled(
        &self,
        peer: &str,
        params: &Value,
        external: Option<CallControl>,
    ) -> Result<Value, DirectError> {
        let started = Instant::now();
        let now = self.backend.now_ms();
        let parsed = match parse_call_params(params) {
            Ok(parsed) => parsed,
            Err(error) => {
                self.record_raw_refusal(peer, params, None, None, &error, now, started)
                    .await;
                return Err(error);
            }
        };
        // Review R5: per-peer call rate limit runs before view lookup/proof merge/Ed25519 work.
        if !self.call_limit.allow(peer, now) {
            let error = DirectError::retry(
                "rate_limited",
                "too many direct group MCP calls from this peer; wait briefly and retry",
                1_000,
            );
            self.record_raw_refusal(peer, params, Some(&parsed), None, &error, now, started)
                .await;
            return Err(error);
        }
        let Some(mut view) = self.backend.view().await else {
            return Err(DirectError::retry(
                "group_unavailable",
                "this device has no canonical group state to admit the call",
                1_000,
            ));
        };

        // Anti-oracle (review R7): reject non-members before epoch/proof reasoning so they
        // neither learn whether this target is ahead or behind nor trigger a proof merge.
        if let Err(error) = admit_membership(peer, &parsed, &view) {
            self.record_raw_refusal(
                peer,
                params,
                Some(&parsed),
                Some(&view),
                &error,
                now,
                started,
            )
            .await;
            return Err(error);
        }

        // Epoch proofs (review R5/R7): a caller may carry canonical fence copies proving newer
        // state, including same-epoch fences such as a member removal. The target's node verifies
        // and merges such a proof before admission; a bare higher epoch number is never accepted.
        // Admission below always runs on the post-merge canonical view, and the verified epoch
        // must still match the caller's claim (a proof that advances past the claimed epoch means
        // the caller is stale: sync and retry).
        //
        // A proof that cannot change the target's canonical state — its highest-generation fence
        // is already the target's head at the target's generation and epoch, or every record is
        // strictly older than the target — is skipped before the merge budget and before the
        // node's action lock. In steady state every call carries such a proof, so only genuinely
        // new/differing proofs (a lagging target, or a same-epoch removal fence) are merged and
        // counted. The skip decision never trusts caller order (review R8): a canonical proof is
        // strictly increasing in generation (oldest first, newest last); anything else is refused
        // as a closed proof error before any skip or merge, so a reordered `[removal(gen+1),
        // head(gen)]` proof cannot bypass the removal merge and leaves the target state untouched.
        let proof_present = parsed
            .epoch_proof
            .as_deref()
            .is_some_and(|proof| !proof.is_empty());
        if parsed.epoch > view.epoch || proof_present {
            let Some(proof) = parsed.epoch_proof.as_deref() else {
                // R5 direction: caller ahead with no proof → the target is the machine to sync.
                let error = proof_direction(
                    parsed.epoch,
                    view.epoch,
                    "the target is behind the caller's group epoch and no canonical proof was attached",
                );
                self.record_raw_refusal(
                    peer,
                    params,
                    Some(&parsed),
                    Some(&view),
                    &error,
                    now,
                    started,
                )
                .await;
                return Err(error);
            };
            let records = match parse_epoch_proof(proof) {
                Ok(records) => records,
                Err(error) => {
                    let error = proof_direction(parsed.epoch, view.epoch, &error.message);
                    self.record_raw_refusal(
                        peer,
                        params,
                        Some(&parsed),
                        Some(&view),
                        &error,
                        now,
                        started,
                    )
                    .await;
                    return Err(error);
                }
            };
            // R8: caller order is untrusted. A canonical chain is strictly increasing in
            // generation (oldest first, newest last). Do not sort or reinterpret an unordered
            // proof before deciding to skip/merge: refuse it as a closed stale_epoch error before
            // any ledger work. A reordered `[removal(gen+1), head(gen)]` proof or a head-id stub
            // hiding a higher-generation record therefore neither skips the removal merge nor
            // mutates the target; the ledger only ever receives a strictly ordered chain and
            // still verifies envelopes, parent links and signatures. Duplicate generations are
            // refused by the same strict-order check.
            if !records
                .windows(2)
                .all(|pair| pair[0].generation < pair[1].generation)
            {
                let error = proof_direction(
                    parsed.epoch,
                    view.epoch,
                    "the epoch proof is not in canonical chain order (strictly increasing generation, newest last)",
                );
                self.record_raw_refusal(
                    peer,
                    params,
                    Some(&parsed),
                    Some(&view),
                    &error,
                    now,
                    started,
                )
                .await;
                return Err(error);
            }
            let newest = records
                .last()
                .expect("parse_epoch_proof returned a non-empty proof");
            let all_at_or_below = records.iter().all(|record| {
                record.generation <= view.generation && record.snapshot.epoch <= view.epoch
            });
            let at_head = newest.id == view.fence_id
                && newest.generation == view.generation
                && newest.snapshot.epoch == view.epoch
                && parsed.epoch == view.epoch
                && all_at_or_below;
            let all_older = records.iter().all(|record| {
                record.generation < view.generation && record.snapshot.epoch < view.epoch
            });
            let adds_nothing = at_head || all_older;
            if !adds_nothing {
                if !self.proof_limit.allow(peer, now) {
                    let error = DirectError::retry(
                        "rate_limited",
                        "too many epoch-proof merges from this peer; wait briefly and retry",
                        1_000,
                    );
                    self.record_raw_refusal(
                        peer,
                        params,
                        Some(&parsed),
                        Some(&view),
                        &error,
                        now,
                        started,
                    )
                    .await;
                    return Err(error);
                }
                let before = view.clone();
                match self.backend.merge_epoch_proof(records).await {
                    Ok(advanced) => {
                        let effective =
                            advanced.fence_id != before.fence_id || advanced.epoch != before.epoch;
                        if effective {
                            view = advanced;
                        } else {
                            // The ledger accepted the proof but canonical state did not change;
                            // an ineffective merge does not consume the budget.
                            self.proof_limit.release(peer);
                        }
                    }
                    Err(_) => {
                        // A rejected proof still reached the ledger and did verification work; its
                        // slot stays counted so a member cannot force unbounded merge work.
                        let error = proof_direction(
                            parsed.epoch,
                            view.epoch,
                            "the target could not verify the caller's canonical epoch proof; the target may need to sync first",
                        );
                        self.record_raw_refusal(
                            peer,
                            params,
                            Some(&parsed),
                            Some(&view),
                            &error,
                            now,
                            started,
                        )
                        .await;
                        return Err(error);
                    }
                }
                if parsed.epoch != view.epoch {
                    let error = proof_direction(
                        parsed.epoch,
                        view.epoch,
                        "the caller's claimed group epoch does not match the verified canonical state",
                    );
                    self.record_raw_refusal(
                        peer,
                        params,
                        Some(&parsed),
                        Some(&view),
                        &error,
                        now,
                        started,
                    )
                    .await;
                    return Err(error);
                }
            }
        }

        let admitted = match admit_target(
            peer,
            &parsed,
            &AdmissionContext {
                view: &view,
                replay: &self.replay,
                now_ms: now,
            },
        ) {
            Ok(admitted) => admitted,
            Err(error) => {
                self.record_refusal(peer, &parsed, &view, &error, now, started)
                    .await;
                return Err(error);
            }
        };

        // Execute locally under the verified holder context, bounded by the caller's deadline so
        // the target returns a structured timeout before the caller gives up. A mesh-channel
        // close cancels the same call through a linked control (the first reason wins).
        let deadline_ms = deadline_ms_for(&parsed);
        let budget = Duration::from_millis(deadline_ms);
        let now_ms = u64::try_from(crate::http::now_ms()).unwrap_or(0);
        let control = call_control(now_ms, deadline_ms);
        let bridge = external.map(|external| {
            let control = control.clone();
            BridgeGuard(tokio::spawn(async move {
                let reason = external.cancelled().await;
                control.cancel(reason);
            }))
        });
        let mut exec = std::pin::pin!(self
            .executor
            .execute_controlled(&admitted, Some(control.clone())));
        let outcome = match tokio::time::timeout(budget, &mut exec).await {
            Ok(outcome) => {
                drop(bridge);
                outcome
            }
            Err(_) => {
                // Deadline: cancel the capability too, and give the cancelled call a short
                // bounded window to write its audit end row before the target answers timeout.
                control.cancel(CancelReason::Deadline);
                let _ = tokio::time::timeout(CANCEL_AUDIT_GRACE, &mut exec).await;
                drop(bridge);
                let elapsed = started.elapsed().as_millis() as u64;
                self.record_execution_row(
                    &admitted,
                    &view,
                    "timeout",
                    Some("timeout"),
                    504,
                    elapsed,
                    now,
                    &CallDiagnostics::default(),
                    None,
                )
                .await;
                return Err(DirectError::new(
                    "target_timeout",
                    "the target did not finish the call before its deadline",
                ));
            }
        };
        let elapsed = started.elapsed().as_millis() as u64;
        if outcome.outcome == "cancelled" {
            // The caller disconnected mid-call: no one reads the answer, but the target's own
            // row and the call audit both end `cancelled` (the response is the structured
            // cancelled tool result, never a normal success).
            self.record_execution_row(
                &admitted,
                &view,
                "cancelled",
                Some(outcome.refusal.as_deref().unwrap_or("cancelled")),
                200,
                elapsed,
                now,
                &outcome.diagnostics,
                outcome.task_id.as_deref(),
            )
            .await;
            return Ok(outcome.response);
        }
        if outcome.outcome == "timeout" {
            let refusal = outcome.refusal.as_deref().unwrap_or("timeout");
            self.record_execution_row(
                &admitted,
                &view,
                "timeout",
                Some(refusal),
                504,
                elapsed,
                now,
                &outcome.diagnostics,
                outcome.task_id.as_deref(),
            )
            .await;
            return Err(DirectError::new(
                "target_timeout",
                "the target did not finish the call before its deadline",
            ));
        }
        let duration_ms = if elapsed == 0 { 1 } else { elapsed };
        let status = 200;
        let answer_bytes = serde_json::to_vec(&outcome.response)
            .map(|encoded| encoded.len())
            .unwrap_or(usize::MAX);
        if answer_bytes > TARGET_ANSWER_BUDGET_BYTES {
            // H1 remote residual: the answer cannot cross one mesh frame. Refuse it compactly
            // here so the gateway relays a structured `answer_too_large` tool error (the target
            // row records the outcome; the tool may have already run).
            let mut diagnostics = outcome.diagnostics.clone();
            diagnostics.error_kind = Some("answer_too_large".to_owned());
            self.record_execution_row_with_ids(
                &admitted,
                &view,
                "error",
                Some("answer_too_large"),
                status,
                outcome.session_id.as_deref(),
                outcome.txn_id.as_deref(),
                duration_ms,
                now,
                &diagnostics,
                outcome.task_id.as_deref(),
            )
            .await;
            return Ok(Self::target_oversized_answer_inner(
                &parsed,
                &outcome.response,
                answer_bytes,
            ));
        }
        self.record_execution_row_with_ids(
            &admitted,
            &view,
            outcome.outcome,
            outcome.refusal.as_deref(),
            status,
            outcome.session_id.as_deref(),
            outcome.txn_id.as_deref(),
            duration_ms,
            now,
            &outcome.diagnostics,
            outcome.task_id.as_deref(),
        )
        .await;
        Ok(outcome.response)
    }

    /// The compact target-side refusal for an answer over [`TARGET_ANSWER_BUDGET_BYTES`]: same
    /// fields as the gateway's self-target mapping, with the run id when the answer named one.
    fn target_oversized_answer_inner(
        parsed: &DirectCallParams,
        response: &Value,
        bytes: usize,
    ) -> Value {
        let id = parsed.request.get("id").cloned().unwrap_or(Value::Null);
        let tool = parsed
            .request
            .pointer("/params/name")
            .and_then(Value::as_str);
        let call = match tool {
            Some(tool) => format!("{tool} on {}", parsed.target),
            None => "the MCP call".to_owned(),
        };
        let run_id = super::caller::response_run_id(response);
        let mut data = json!({
            "code": "answer_too_large",
            "trace": parsed.trace,
            "cause": "frame_limit",
            "target": parsed.target,
            "tool": tool,
            "may_have_run": true,
            "frame_bytes": bytes,
            "frame_limit": summrise_mesh::frame::MAX_FRAME_BYTES,
            "next_action": "The tool ran and its answer was over the target's response budget for the 1 MiB group mesh frame, so the answer was not delivered. Check the target's Activity; for runs.exec redirect output to a file and read it with files.read; do not re-run blindly.",
        });
        if let Some(run_id) = &run_id {
            data["run_id"] = json!(run_id);
        }
        let text = format!(
            "{call} ran, but its answer ({bytes} bytes) exceeded the target's response budget for the 1 MiB group mesh frame, so it was not delivered; the tool may have had side effects{}. Check the target's Activity before retrying; for runs.exec redirect the command's output to a file and read it with files.read.",
            run_id
                .as_ref()
                .map(|id| format!(" (run {id})"))
                .unwrap_or_default()
        );
        json!({
            "jsonrpc": "2.0",
            "id": id,
            "result": {
                "content": [{ "type": "text", "text": text }],
                "isError": true,
                "structuredContent": data,
            },
        })
    }

    /// Handle one member-authorized `audit.read` request: only this device's group-scope rows,
    /// never local-only rows, bounded to 200.
    pub async fn audit_read(&self, peer: &str, params: &Value) -> Result<Value, DirectError> {
        let started = Instant::now();
        let now = self.backend.now_ms();
        if !self.audit_limit.allow(peer, now) {
            return Err(DirectError::retry(
                "rate_limited",
                "too many Activity reads from this peer; wait briefly and retry",
                1_000,
            ));
        }
        let object = params.as_object().ok_or_else(|| {
            DirectError::new("invalid_request", "audit.read params must be one object")
        })?;
        for key in object.keys() {
            if !matches!(key.as_str(), "group_id" | "limit" | "before_ms") {
                return Err(DirectError::new(
                    "invalid_request",
                    "audit.read accepts only group_id, limit and before_ms",
                ));
            }
        }
        let limit = match object.get("limit") {
            None => 50usize,
            Some(value) => value
                .as_u64()
                .map(|value| value.clamp(1, 200) as usize)
                .ok_or_else(|| {
                    DirectError::new("invalid_request", "audit.read limit must be a number")
                })?,
        };
        let before_ms = match object.get("before_ms") {
            None | Some(Value::Null) => None,
            Some(value) => Some(value.as_u64().filter(|ms| *ms > 0).ok_or_else(|| {
                DirectError::new(
                    "invalid_request",
                    "audit.read before_ms must be a positive whole millisecond timestamp",
                )
            })?),
        };
        let Some(view) = self.backend.view().await else {
            return Err(DirectError::retry(
                "group_unavailable",
                "this device has no canonical group state",
                1_000,
            ));
        };
        if !view.is_member(peer) {
            return Err(DirectError::new(
                "not_a_member",
                "only a current member can read group Activity rows",
            ));
        }
        if let Some(group_id) = object.get("group_id").and_then(Value::as_str) {
            if group_id != view.group_id {
                return Err(DirectError::new(
                    "not_a_member",
                    "that group is not this device's group",
                ));
            }
        }
        let _ = started;
        let (rows, has_more) = self
            .backend
            .audit()
            .read_page_before(limit, before_ms)
            .await;
        let rows = serde_json::to_value(&rows).unwrap_or_else(|_| json!([]));
        Ok(json!({
            "rows": rows,
            "has_more": has_more,
            "observed_ms": self.backend.now_ms(),
        }))
    }

    #[allow(clippy::too_many_arguments)]
    async fn record_execution_row(
        &self,
        admitted: &AdmittedCall,
        view: &DirectStateView,
        outcome: &str,
        refusal: Option<&str>,
        status: u16,
        elapsed: u64,
        now: u64,
        diagnostics: &CallDiagnostics,
        task_id: Option<&str>,
    ) {
        self.record_execution_row_with_ids(
            admitted,
            view,
            outcome,
            refusal,
            status,
            admitted.session_hint.as_deref(),
            admitted.txn_hint.as_deref(),
            elapsed.max(1),
            now,
            diagnostics,
            task_id,
        )
        .await;
    }

    #[allow(clippy::too_many_arguments)]
    async fn record_execution_row_with_ids(
        &self,
        admitted: &AdmittedCall,
        view: &DirectStateView,
        outcome: &str,
        refusal: Option<&str>,
        status: u16,
        session_id: Option<&str>,
        txn_id: Option<&str>,
        duration_ms: u64,
        now: u64,
        diagnostics: &CallDiagnostics,
        task_id: Option<&str>,
    ) {
        let hold = &admitted.hold;
        let token_id = admitted.token_id.as_deref().unwrap_or("");
        // The gateway-stamped client attribution travels in the forwarded request; the target row
        // records it as display attribution only (never authorization).
        let hint = ClientHint::from_request(&admitted.request);
        let row = GroupAuditRow::new(RowFacts {
            role: RowRole::Target,
            ts_ms: now,
            trace: &admitted.trace,
            group_id: &view.group_id,
            caller_device_id: &admitted.caller_device_id,
            target_device_id: &view.this_device_id,
            door: admitted.door.as_str(),
            credential_kind: admitted.credential_kind,
            credential_id: &admitted.credential_id,
            credential_name: token_display_name(&view.snapshot.tokens, token_id).as_deref(),
            client_id: hint.as_ref().and_then(|hint| hint.id.as_deref()),
            client_name: hint.as_ref().and_then(|hint| hint.name.as_deref()),
            client_version: hint.as_ref().and_then(|hint| hint.version.as_deref()),
            token_id,
            holder_id: &hold.holder_id(),
            method: &admitted.method,
            tool: admitted.tool.as_deref(),
            session_id,
            txn_id,
            task_id,
            epoch: view.epoch,
            duration_ms,
            status,
            outcome,
            refusal,
            diagnostics: diagnostics.clone(),
            reached: true,
        });
        self.backend.audit().append(&row).await;
    }

    async fn record_refusal(
        &self,
        peer: &str,
        parsed: &DirectCallParams,
        view: &DirectStateView,
        error: &DirectError,
        now: u64,
        started: Instant,
    ) {
        let _ = peer;
        let matched = matched_fleet_token(parsed, view);
        let hold = match (&parsed.door, &parsed.credential) {
            (_, super::frame::DirectCredential::PageGrant { grant }) => {
                DirectHold::page(peer, grant.page_holder.clone())
            }
            (_, super::frame::DirectCredential::FleetToken { .. }) => {
                // Never write a presented bearer; only a hash-matched record contributes its id.
                match matched {
                    Some(record) => DirectHold::token(record.id.clone(), peer.to_owned()),
                    None => DirectHold::token("unmatched", peer.to_owned()),
                }
            }
        };
        let tool = parsed
            .request
            .pointer("/params/name")
            .and_then(Value::as_str)
            .map(str::to_owned);
        let method = parsed
            .request
            .get("method")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_owned();
        let credential_kind = match parsed.door {
            super::frame::Door::Page => "page_grant",
            super::frame::Door::Fleet => "fleet_token",
        };
        let token_id = matched.map(|record| record.id.as_str()).unwrap_or("");
        let credential_id = match parsed.door {
            super::frame::Door::Page => hold.holder_id(),
            super::frame::Door::Fleet => token_id.to_owned(),
        };
        let credential_name =
            matched.and_then(|record| token_display_name(&view.snapshot.tokens, &record.id));
        let hint = ClientHint::from_request(&parsed.request);
        let row = GroupAuditRow::new(RowFacts {
            role: RowRole::Target,
            ts_ms: now,
            trace: &parsed.trace,
            group_id: &view.group_id,
            caller_device_id: peer,
            target_device_id: &view.this_device_id,
            door: parsed.door.as_str(),
            credential_kind,
            credential_id: &credential_id,
            credential_name: credential_name.as_deref(),
            client_id: hint.as_ref().and_then(|hint| hint.id.as_deref()),
            client_name: hint.as_ref().and_then(|hint| hint.name.as_deref()),
            client_version: hint.as_ref().and_then(|hint| hint.version.as_deref()),
            // A hash-matched active record names the token; an unknown/revoked or malformed
            // bearer leaves the id and name empty (never the presented bearer).
            token_id,
            holder_id: &hold.holder_id(),
            method: &method,
            tool: tool.as_deref(),
            session_id: None,
            txn_id: None,
            task_id: None,
            epoch: view.epoch,
            duration_ms: started.elapsed().as_millis() as u64,
            status: error.http_status(),
            outcome: "refused",
            refusal: Some(&error.code),
            diagnostics: CallDiagnostics::default(),
            reached: true,
        });
        self.backend.audit().append(&row).await;
    }

    /// A refusal before `parse_call_params` produced a typed frame: extract only what is safe
    /// (valid trace/ids/closed kind), never the raw credential or body.
    #[allow(clippy::too_many_arguments)] // peer, raw frame, parsed/view context, error, clock and start are distinct facts
    async fn record_raw_refusal(
        &self,
        peer: &str,
        raw: &Value,
        parsed: Option<&DirectCallParams>,
        view: Option<&DirectStateView>,
        error: &DirectError,
        now: u64,
        started: Instant,
    ) {
        let trace = raw
            .get("trace")
            .and_then(Value::as_str)
            .filter(|trace| super::admission::valid_trace(trace))
            .unwrap_or("");
        if trace.is_empty() {
            // A malformed frame without a valid trace is not written to the bounded audit store
            // (it cannot be joined and must not be a write-amplification vector). The refusal and
            // the closed error still answer; O9 owns per-caller refusal rate limiting.
            return;
        }
        let Some(view) = view else { return };
        let Some(parsed) = parsed else {
            // Malformed frame with a valid trace: minimal closed row, no raw fields echoed.
            let row = GroupAuditRow::new(RowFacts {
                role: RowRole::Target,
                ts_ms: now,
                trace,
                group_id: &view.group_id,
                caller_device_id: peer,
                target_device_id: &view.this_device_id,
                door: raw.get("door").and_then(Value::as_str).unwrap_or(""),
                credential_kind: "",
                credential_id: "",
                credential_name: None,
                client_id: None,
                client_name: None,
                client_version: None,
                token_id: "",
                holder_id: "",
                method: "",
                tool: None,
                session_id: None,
                txn_id: None,
                task_id: None,
                epoch: view.epoch,
                duration_ms: started.elapsed().as_millis() as u64,
                status: error.http_status(),
                outcome: "refused",
                refusal: Some(&error.code),
                diagnostics: CallDiagnostics::default(),
                reached: true,
            });
            self.backend.audit().append(&row).await;
            return;
        };
        self.record_refusal(peer, parsed, view, error, now, started)
            .await;
    }
}

/// The active fleet-token record whose hash matches the presented bearer, if any. Refusals
/// before a hash match (malformed, unknown, revoked tombstone) resolve to `None`, so the audit
/// row never echoes an unverified token id or name.
fn matched_fleet_token<'a>(
    parsed: &DirectCallParams,
    view: &'a DirectStateView,
) -> Option<&'a crate::group::fence::TokenRecord> {
    if parsed.door != super::frame::Door::Fleet {
        return None;
    }
    let super::frame::DirectCredential::FleetToken { token } = &parsed.credential else {
        return None;
    };
    if !super::frame::is_fleet_token_shape(token) {
        return None;
    }
    let hash = super::frame::token_hash(token);
    view.snapshot
        .tokens
        .iter()
        .find(|record| record.token_hash == hash)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tool_list_filter_keeps_only_covered_tools_and_patterns() {
        let mut response = json!({
            "jsonrpc": "2.0", "id": 1,
            "result": {"tools": [
                {"name": "files.list"}, {"name": "files.read"}, {"name": "terminal.create"}
            ]}
        });
        filter_tools_list(&mut response, &["files.*".to_owned()]);
        let names: Vec<&str> = response["result"]["tools"]
            .as_array()
            .expect("tools")
            .iter()
            .filter_map(|tool| tool["name"].as_str())
            .collect();
        assert_eq!(names, vec!["files.list", "files.read"]);
    }

    fn params_for_deadline(request: Value, deadline_ms: Option<u64>) -> DirectCallParams {
        DirectCallParams {
            group_id: "33".repeat(32),
            target: "22".repeat(32),
            trace: "ab".repeat(16),
            request,
            caller_device_id: "11".repeat(32),
            epoch: 1,
            door: crate::group::direct_mcp::frame::Door::Fleet,
            credential: crate::group::direct_mcp::frame::DirectCredential::FleetToken {
                token: "srm_".to_owned(),
            },
            deadline_ms,
            epoch_proof: None,
        }
    }

    #[test]
    fn target_deadline_is_the_smaller_of_the_caller_and_class_budget() {
        // Class budgets: tools/list 25 s, ordinary call 55 s, runs.* 625 s (O10 dial_wait), minus
        // the one-second margin the caller reserves for a structured timeout.
        let list = json!({"jsonrpc":"2.0","id":1,"method":"tools/list","params":{}});
        let run = json!({"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"runs.exec","arguments":{}}});
        assert_eq!(
            deadline_ms_for(&params_for_deadline(list.clone(), None)),
            24_000
        );
        assert_eq!(
            deadline_ms_for(&params_for_deadline(list.clone(), Some(5_000))),
            5_000
        );
        assert_eq!(
            deadline_ms_for(&params_for_deadline(list, Some(9_999_999))),
            24_000
        );
        assert_eq!(
            deadline_ms_for(&params_for_deadline(run.clone(), None)),
            624_000
        );
        assert_eq!(
            deadline_ms_for(&params_for_deadline(run.clone(), Some(10_000))),
            10_000
        );
        assert_eq!(
            deadline_ms_for(&params_for_deadline(run, Some(650_000))),
            624_000,
            "a caller cannot extend a runs.* call past the class ceiling"
        );
    }

    fn admitted_for(request: Value, tool: &str) -> AdmittedCall {
        AdmittedCall {
            request,
            method: "tools/call".to_owned(),
            tool: Some(tool.to_owned()),
            hold: DirectHold::token("77", "11".repeat(32)),
            credential_kind: "fleet_token",
            credential_id: "77".to_owned(),
            token_id: Some("77".to_owned()),
            caller_device_id: "11".repeat(32),
            door: crate::group::direct_mcp::frame::Door::Fleet,
            allow_destructive: false,
            scope: Vec::new(),
            tool_list_filter: None,
            trace: "ab".repeat(16),
            session_hint: None,
            txn_hint: None,
        }
    }

    #[test]
    fn result_extraction_reads_json_content_for_terminal_create_txn_begin_and_runs_exec() {
        // terminal.create: the text content's `id` is the session id.
        let created = json!({
            "jsonrpc": "2.0", "id": 1,
            "result": {
                "isError": false,
                "content": [{"type": "text", "text": "{\"id\":\"term-1\",\"kind\":\"pty\",\"shell\":\"bash\"}"}]
            }
        });
        let call = admitted_for(created.clone(), "terminal.create");
        let (session, txn) = extract_ids(&created, &call);
        assert_eq!(session.as_deref(), Some("term-1"));
        assert!(txn.is_none());

        // txn.begin: the text content's `txn` is the transaction id.
        let begun = json!({
            "jsonrpc": "2.0", "id": 2,
            "result": {
                "isError": false,
                "content": [{"type": "text", "text": "{\"txn\":\"txn-atomic-1\",\"state\":\"open\"}"}]
            }
        });
        let call = admitted_for(begun.clone(), "txn.begin");
        let (session, txn) = extract_ids(&begun, &call);
        assert!(session.is_none());
        assert_eq!(txn.as_deref(), Some("txn-atomic-1"));

        // runs.exec completed envelope: run id and exit code from the JSON content.
        let long = json!({
            "jsonrpc": "2.0", "id": 3,
            "result": {
                "isError": false,
                "content": [{"type": "text", "text": "{\"id\":\"run-long\",\"exit_code\":0,\"timed_out\":false,\"stdout\":\"done\"}"}]
            }
        });
        let call = admitted_for(long.clone(), "runs.exec");
        let diagnostics = diagnostics_from_response(Some("runs.exec"), &long);
        assert_eq!(diagnostics.run_id.as_deref(), Some("run-long"));
        assert_eq!(diagnostics.exit_code, Some(0));
        let (session, txn) = extract_ids(&long, &call);
        assert!(session.is_none() && txn.is_none());

        // runs.exec accepted envelope (wait:false): the run id only.
        let short = json!({
            "jsonrpc": "2.0", "id": 4,
            "result": {
                "isError": false,
                "content": [{"type": "text", "text": "{\"id\":\"run-short\",\"state\":\"accepted\",\"accepted\":true}"}]
            }
        });
        let diagnostics = diagnostics_from_response(Some("runs.exec"), &short);
        assert_eq!(diagnostics.run_id.as_deref(), Some("run-short"));
        assert_eq!(diagnostics.exit_code, None);
    }

    #[test]
    fn direct_call_control_deadline_is_absolute_unix_ms() {
        let now_ms = 1_797_756_000_000u64;
        let control = call_control(now_ms, 624_000);
        assert_eq!(control.deadline_ms(), now_ms + 624_000);
        assert!(!control.deadline_passed(now_ms));
        assert!(!control.deadline_passed(now_ms + 623_999));
        assert!(control.deadline_passed(now_ms + 624_000));
    }

    #[test]
    fn peer_rate_limit_is_bounded_and_recovers_after_the_window() {
        let limit = PeerRateLimit::new(3, 60_000);
        assert!(limit.allow("peer-a", 1_000));
        assert!(limit.allow("peer-a", 1_001));
        assert!(limit.allow("peer-a", 1_002));
        assert!(
            !limit.allow("peer-a", 1_003),
            "fourth call in the window is limited"
        );
        assert!(limit.allow("peer-b", 1_003), "another peer is independent");
        assert!(
            limit.allow("peer-a", 61_002),
            "the window slides after a minute"
        );
    }

    #[test]
    fn response_outcome_names_errors_and_ok() {
        assert_eq!(response_outcome(&json!({"result": {"content": []}})), "ok");
        assert_eq!(
            response_outcome(&json!({"result": {"isError": true}})),
            "error"
        );
        assert_eq!(
            response_outcome(&json!({"error": {"code": -32601}})),
            "error"
        );
    }

    #[test]
    fn oversized_target_answer_is_a_compact_answer_too_large_tool_error() {
        let request = json!({
            "jsonrpc": "2.0", "id": 7, "method": "tools/call",
            "params": { "name": "memory.export", "arguments": {} }
        });
        let parsed = params_for_deadline(request, None);
        let big = json!({
            "jsonrpc": "2.0", "id": 7,
            "result": { "content": [{ "type": "text", "text": "x".repeat(1_100_000) }], "isError": false }
        });
        let bytes = serde_json::to_vec(&big).expect("big answer encodes").len();
        assert!(bytes > TARGET_ANSWER_BUDGET_BYTES);
        let compact = DirectTarget::target_oversized_answer_inner(&parsed, &big, bytes);
        assert_eq!(compact["id"], 7, "{compact}");
        assert_eq!(compact["result"]["isError"], true, "{compact}");
        let data = &compact["result"]["structuredContent"];
        assert_eq!(data["code"], "answer_too_large", "{compact}");
        assert_eq!(data["cause"], "frame_limit", "{compact}");
        assert_eq!(data["target"], "22".repeat(32), "{compact}");
        assert_eq!(data["tool"], "memory.export", "{compact}");
        assert_eq!(data["may_have_run"], true, "{compact}");
        assert_eq!(data["frame_bytes"], bytes, "{compact}");
        assert_eq!(data["frame_limit"], 1_048_576, "{compact}");
        let text = compact["result"]["content"][0]["text"]
            .as_str()
            .expect("a text block");
        assert!(
            text.contains("memory.export") && text.contains("response budget"),
            "{compact}"
        );
        assert!(
            serde_json::to_vec(&compact).expect("compact encodes").len() < 4096,
            "the replacement answer is tiny and always fits one mesh frame"
        );

        // A run id named by the oversized answer travels in the compact refusal.
        let with_run = json!({
            "jsonrpc": "2.0", "id": 7,
            "result": { "content": [{ "type": "text", "text": "{}" }], "structuredContent": { "run_id": "run-abc" } }
        });
        let compact = DirectTarget::target_oversized_answer_inner(&parsed, &with_run, 1_100_000);
        assert_eq!(
            compact["result"]["structuredContent"]["run_id"], "run-abc",
            "{compact}"
        );
    }
}
