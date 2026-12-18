//! Answering one forwarded request frame on a served mesh channel.
//!
//! Split out of `mesh.rs` as a behavior-preserving move; `mesh.rs` re-exports these items at
//! `crate::mesh::*` and the mesh tests reach them through `super::*`.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use ed25519_dalek::VerifyingKey;
use serde_json::{json, Value};

use crate::mcp::{Arrival, Caller, DeviceServer};
use crate::remote::{self, RemoteFrame, RouteDoor};

use super::read;

/// How long a cancelled asynchronous tool gets to stop cleanly (e.g. `runs.exec` killing its
/// process group and returning its structured cancel) before the target answers anyway. The class
/// table leaves 5 s between the tool budget and the gateway's answer wait; 2 s fits inside it.
pub(crate) const CANCEL_GRACE: Duration = Duration::from_secs(2);

/// The in-flight forwarded calls on one served mesh session, keyed by their 32-hex trace, so an
/// explicit cancel frame (or a test) can reach the running call's [`remote::CallControl`].
#[derive(Default)]
pub(crate) struct CallRegistry {
    calls: Mutex<HashMap<String, remote::CallControl>>,
}

impl CallRegistry {
    pub(crate) fn insert(&self, trace: &str, control: remote::CallControl) {
        if let Ok(mut calls) = self.calls.lock() {
            calls.insert(trace.to_owned(), control);
        }
    }

    pub(crate) fn remove(&self, trace: &str) {
        if let Ok(mut calls) = self.calls.lock() {
            calls.remove(trace);
        }
    }

    /// Cancel the call with `trace`; returns whether a live call was found. A finished or unknown
    /// trace is `false`, never an error.
    pub(crate) fn cancel(&self, trace: &str, reason: remote::CancelReason) -> bool {
        let control = self
            .calls
            .lock()
            .ok()
            .and_then(|calls| calls.get(trace).cloned());
        match control {
            Some(control) => {
                control.cancel(reason);
                true
            }
            None => false,
        }
    }
}

/// Wait until the caller's mesh channel reports closed; pending forever when there is no channel
/// watcher (the direct test seam).
pub(crate) async fn channel_closed(closed: Option<&mut tokio::sync::watch::Receiver<bool>>) {
    match closed {
        Some(receiver) => {
            while receiver.changed().await.is_ok() {
                if *receiver.borrow() {
                    return;
                }
            }
        }
        None => std::future::pending::<()>().await,
    }
}

/// Admit one request frame's grant and run its request, or answer the refusal.
///
/// `None` means the payload was not a remote frame at all, so there is nothing to correlate an
/// answer with; the connection stays open for the next frame. This is the test seam; the served
/// channel calls [`answer_inner`] with its close watcher and in-flight registry.
#[cfg(test)] // test seam over answer_inner; production passes the close watcher to answer_inner directly
pub(crate) async fn answer(
    server: &DeviceServer,
    key: &VerifyingKey,
    device_id: &str,
    peer: &str,
    payload: &Value,
    route: Option<&RouteDoor<'_>>,
    principal: Option<&remote::PrincipalDoor<'_>>,
) -> Option<Value> {
    answer_inner(
        server, key, device_id, peer, payload, route, principal, None, None,
    )
    .await
}

/// [`answer`] with the served channel's close watcher and in-flight call registry (O10).
#[allow(clippy::too_many_arguments)]
pub(crate) async fn answer_inner(
    server: &DeviceServer,
    key: &VerifyingKey,
    device_id: &str,
    peer: &str,
    payload: &Value,
    route: Option<&RouteDoor<'_>>,
    principal: Option<&remote::PrincipalDoor<'_>>,
    calls: Option<&Arc<CallRegistry>>,
    mut closed: Option<&mut tokio::sync::watch::Receiver<bool>>,
) -> Option<Value> {
    let admission_started = Instant::now();
    let frame: RemoteFrame = match serde_json::from_value(payload.clone()) {
        Ok(frame) => frame,
        Err(error) => {
            eprintln!("summrise-device: a mesh peer sent a malformed frame: {error}");
            return None;
        }
    };

    let request_id = frame
        .mcp
        .as_ref()
        .and_then(|mcp| mcp.get("id"))
        .cloned()
        .unwrap_or(Value::Null);
    let tool = frame
        .mcp
        .as_ref()
        .and_then(remote::requested_tool)
        .map(str::to_owned);

    let admitted = match remote::admit_mesh(
        &frame,
        device_id,
        Some(key),
        crate::http::now_ms(),
        server.nonces(),
        principal,
        route,
        Some(&remote::PeerDoor {
            peer,
            revocations: server.revocations(),
        }),
    ) {
        Ok(envelope) => envelope,
        Err(refusal) => {
            server
                .audit_refused(
                    tool.as_deref().unwrap_or("(unknown)"),
                    refusal.detail(),
                    Arrival::Mesh,
                    Some(peer),
                )
                .await;
            return Some(json!({
                "id": frame.id,
                "error": remote::jsonrpc_error(
                    request_id,
                    remote::GRANT_REFUSAL_CODE,
                    refusal.message(),
                ),
            }));
        }
    };

    // A verified control-only fact confirmed the pin and is not a call: return no answer, no
    // refusal audit row and no journal row (M5 P7, D3). A forged or broken fact never reaches
    // here: admission returned `BadSignature` and the refusal path above answers and audits.
    //
    // The fact never teaches the group host's peer id. A control fact is replayable and is
    // delivered to every registered member, and the mesh channel only proves which peer sent
    // this copy; the sender is not bound to the hub identity. Deriving `host_peer_id` from the
    // sender would let any member replay the fact to a member that has not configured a host yet
    // and become its "host", receiving the fleet bearer in `/mcp/all` forwards and the page's
    // tool calls. The address is set only by an explicit join (`POST /api/group/join`) or by an
    // upgrade-seeded `group-client.json`.
    if matches!(admitted, remote::Admitted::Control) {
        return None;
    }
    // S4b: the one internal unary read route (`journal.read`/`journal.day`/`journal.get`) runs
    // after the same admission pass as every mesh call, before any MCP dispatch. A read is a
    // grant-authority internal route: a token- or principal-admitted frame is refused (one deny
    // pair) rather than allowed to reach the capability without a grant.
    if payload.get(read::READ_MEMBER).is_some() {
        if !matches!(admitted, remote::Admitted::Grant(_)) {
            server
                .audit_refused(
                    tool.as_deref().unwrap_or("(unknown)"),
                    "read_requires_grant",
                    Arrival::Mesh,
                    Some(peer),
                )
                .await;
            return Some(json!({
                "id": frame.id,
                "error": remote::jsonrpc_error(
                    request_id,
                    remote::GRANT_REFUSAL_CODE,
                    "a read frame needs a grant and route",
                ),
            }));
        }
        return Some(read::answer(server, peer, &frame, payload).await);
    }

    let caller = match &admitted {
        remote::Admitted::Grant(envelope) => Caller::Granted {
            grant: &envelope.grant,
            arrival: Arrival::Mesh,
            peer: Some(peer),
            trace: frame.trace.as_deref(),
        },
        remote::Admitted::Token(scope) => Caller::Console {
            token_id: &scope.token_id,
            scopes: &scope.scopes,
            allow_destructive: scope.allow_destructive,
            arrival: Arrival::Mesh,
            trace: frame.trace.as_deref(),
        },
        remote::Admitted::Principal(principal) => Caller::Principal {
            principal,
            arrival: Arrival::Mesh,
            trace: frame.trace.as_deref(),
        },
        remote::Admitted::Control => unreachable!("control-only frames returned above"),
    };
    let Some(mcp) = frame.mcp.as_ref() else {
        // The mesh carries MCP exchanges only; a frame without one is malformed for this transport.
        return None;
    };
    let admission_ms = elapsed_ms(admission_started);
    // The target-side deadline/cancel control (O10). The gateway's answer-wait end rides in the
    // frame; an older gateway sends none and the class budget is derived from the request. The
    // tool budget inside the target is always below the gateway's wait, so a structured
    // timeout/cancel reaches the gateway before it would give up — never a 502 while the tool runs.
    let now_ms = u64::try_from(crate::http::now_ms()).unwrap_or(0);
    let frame_deadline = payload.get("deadline_ms").and_then(Value::as_u64);
    let deadline_ms =
        crate::entry::mcp::forward::target_execution_deadline_ms(mcp, frame_deadline, now_ms);
    let control = remote::CallControl::new(deadline_ms);
    let trace = frame.trace.clone().filter(|trace| !trace.is_empty());
    if let (Some(calls), Some(trace)) = (calls, trace.as_deref()) {
        calls.insert(trace, control.clone());
    }
    let execute_started = Instant::now();
    let tool_started;
    let response = if let Some(reason) = control.reason().or_else(|| {
        control
            .deadline_passed(now_ms)
            .then_some(remote::CancelReason::Deadline)
    }) {
        // The deadline passed before the tool started (or a cancel beat the dispatch): refuse
        // honestly without running anything.
        tool_started = false;
        remote::cancelled_answer(
            mcp,
            tool.as_deref(),
            trace.as_deref(),
            device_id,
            reason,
            false,
            json!({ "tool_started": false }),
        )
    } else {
        // Arm the deadline timer: one sleep until the target's tool deadline, then cancel.
        let timer = {
            let control = control.clone();
            let wait = Duration::from_millis(deadline_ms.saturating_sub(now_ms));
            tokio::spawn(async move {
                tokio::time::sleep(wait).await;
                control.cancel(remote::CancelReason::Deadline);
            })
        };
        let handle = server.handle_controlled(mcp, caller, Some(control.clone()));
        tokio::pin!(handle);
        let mut finished: Option<Value> = None;
        let mut cancel_reason: Option<remote::CancelReason> = None;
        tokio::select! {
            response = &mut handle => finished = Some(response),
            reason = control.cancelled() => cancel_reason = Some(reason),
            _ = channel_closed(closed) => {
                control.cancel(remote::CancelReason::CallerDisconnected);
                cancel_reason = Some(remote::CancelReason::CallerDisconnected);
            }
        }
        if let Some(reason) = cancel_reason {
            // Give the tool a bounded grace to stop cleanly: `runs.exec` kills its process group
            // and returns its structured cancel with the run id; a tool that cannot stop is
            // answered with the structured timeout/cancel below while it is dropped.
            match tokio::time::timeout(CANCEL_GRACE, &mut handle).await {
                Ok(response) => finished = Some(response),
                Err(_) => {
                    let _ = reason;
                }
            }
        }
        timer.abort();
        tool_started = true;
        match finished {
            Some(response) => response,
            None => {
                let reason = control.reason().unwrap_or(remote::CancelReason::Deadline);
                remote::cancelled_answer(
                    mcp,
                    tool.as_deref(),
                    trace.as_deref(),
                    device_id,
                    reason,
                    true,
                    json!({ "tool_started": true }),
                )
            }
        }
    };
    let execute_ms = elapsed_ms(execute_started);
    let encode_started = Instant::now();
    // The answer is serialized once more when the mesh frame is written; measuring one encoding
    // pass keeps the stage honest without changing the wire.
    let _ = serde_json::to_vec(&response);
    let encode_ms = elapsed_ms(encode_started);
    if let (Some(calls), Some(trace)) = (calls, trace.as_deref()) {
        calls.remove(trace);
    }
    if let Some(trace) = trace.as_deref() {
        let outcome = response.get("result").or_else(|| response.get("error"));
        let code = outcome
            .and_then(|outcome| outcome.get("structuredContent"))
            .and_then(|data| data.get("code"))
            .or_else(|| {
                outcome
                    .and_then(|outcome| outcome.get("data"))
                    .and_then(|data| data.get("code"))
            })
            .and_then(Value::as_str);
        let cause = match code {
            Some("timeout") => Some("timeout"),
            Some("cancelled") => Some("cancelled"),
            _ => None,
        };
        server
            .record_target_stage(&crate::entry::audit::McpStageRow {
                ts_ms: crate::http::now_ms(),
                kind: crate::entry::audit::MCP_STAGE_KIND,
                side: "target",
                trace,
                target: Some(device_id),
                tool: tool.as_deref(),
                status: 200,
                cause,
                may_have_run: Some(tool_started),
                total_ms: admission_ms
                    .saturating_add(execute_ms)
                    .saturating_add(encode_ms),
                admission_ms: Some(admission_ms),
                execute_ms: Some(execute_ms),
                encode_ms: Some(encode_ms),
                auth_ms: None,
                lookup_ms: None,
                prepare_ms: None,
            })
            .await;
    }
    if response.get("error").is_some() {
        Some(json!({ "id": frame.id, "error": response }))
    } else {
        Some(json!({ "id": frame.id, "result": response }))
    }
}

/// Milliseconds as `u64` (saturating).
pub(crate) fn elapsed_ms(started: Instant) -> u64 {
    u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX)
}
