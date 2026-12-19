//! A remote frame and the grant it carries, admitted once for every transport.
//!
//! One transport delivers the frame — a mesh channel (the device→console WebSocket retired with
//! S5 P4); every door still reaches the same decision about it: the signature against the root key
//! compiled into this device, the device the grant names, its expiry with the clock-skew allowance,
//! and the tool a `tools/call` asks for. The decision lives here, in one function, so a rule fixed
//! on one door cannot stay broken on another.
//!
//! The frame is `{"id":"…","mcp":{...},"grant":{"grant":{...},"signature":"..."}}`, and the device
//! answers `{"id","result"|"error"}`. The grant is optional here so that a frame which carries none
//! is a typed refusal the caller can audit, rather than a frame that cannot be correlated with its
//! answer.

pub(crate) use summrise_protocol::{
    Frame as RemoteFrame, GrantEnvelope, PrincipalCredential, TokenScope, MAX_CREDENTIAL_BYTES,
};

use serde_json::Value;
use tokio::sync::watch;

mod admission;
mod doors;
mod helpers;
mod nonce;
mod pass;
mod refusal;
mod route;

#[cfg(test)]
pub(crate) use admission::admit_max_age_with;
pub(crate) use admission::{
    admit_max_age, c4_epoch_confirm_enabled, c4_max_age_enabled, grant_key_from_process,
    GRANT_REFUSAL_CODE,
};
pub(crate) use doors::{admit_principal, role_permitted, Admitted, PeerDoor, PrincipalDoor};
pub(crate) use helpers::{jsonrpc_error, requested_tool};
pub(crate) use nonce::NonceLog;
pub(crate) use pass::{admit_grant_with_tool, admit_with_principal, Transport};
pub(crate) use refusal::GrantRefusal;
pub(crate) use route::{admit_mesh, admit_mesh_stream, RouteDoor, StreamAdmitted};

/// Why one target-side MCP call is being cancelled before it answers.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum CancelReason {
    /// The call's own target budget expired.
    Deadline,
    /// The caller's mesh channel closed (caller disconnect or gateway gone).
    CallerDisconnected,
    /// The caller sent an explicit cancel for this call.
    CallerCancelled,
}

impl CancelReason {
    /// The closed `data.code` the target answers: a deadline is a timeout, a disconnect a cancel.
    pub(crate) fn code(self) -> &'static str {
        match self {
            CancelReason::Deadline => "timeout",
            CancelReason::CallerDisconnected | CancelReason::CallerCancelled => "cancelled",
        }
    }

    /// The closed cause name for audit rows and structured answers.
    pub(crate) fn cause(self) -> &'static str {
        match self {
            CancelReason::Deadline => "deadline",
            CancelReason::CallerDisconnected => "caller_disconnected",
            CancelReason::CallerCancelled => "caller_cancelled",
        }
    }
}

/// How long a caller waits for a cancelled call to end (tool stop + audit end row) before
/// dropping it: bounded so a mesh channel close never hangs the receive loop's producer.
pub(crate) const CANCEL_DRAIN_GRACE: std::time::Duration = std::time::Duration::from_millis(2_500);

/// The deadline and best-effort cancellation state one target-side MCP call carries (O10).
///
/// The gateway sends the absolute deadline in the forwarded frame; the target derives the tool
/// deadline from the class budget when an older gateway sends none. Cancellation is a watch
/// channel so the target's async tool wrapper and the blocking `runs.exec` wait observe the same
/// first reason: deadline expiry, caller disconnect (the mesh channel closed), or an explicit
/// cancel.
#[derive(Clone)]
pub(crate) struct CallControl {
    deadline_ms: u64,
    cancel: watch::Sender<Option<CancelReason>>,
}

impl CallControl {
    /// One call's control: it must answer by `deadline_ms` (Unix milliseconds).
    pub(crate) fn new(deadline_ms: u64) -> Self {
        let (cancel, _) = watch::channel(None);
        Self {
            deadline_ms,
            cancel,
        }
    }

    /// The absolute deadline (Unix milliseconds) this call must answer by.
    pub(crate) fn deadline_ms(&self) -> u64 {
        self.deadline_ms
    }

    /// Whether the deadline has already passed at `now_ms`.
    pub(crate) fn deadline_passed(&self, now_ms: u64) -> bool {
        now_ms >= self.deadline_ms
    }

    /// Cancel the call for `reason`; the first reason wins.
    pub(crate) fn cancel(&self, reason: CancelReason) {
        self.cancel.send_if_modified(|slot| {
            if slot.is_none() {
                *slot = Some(reason);
                true
            } else {
                false
            }
        });
    }

    /// Whether `other` observes the same cancellation signal as this control (both clones of one
    /// call's control). Used to find the in-flight entries of a closed session.
    pub(crate) fn same_signal(&self, other: &CallControl) -> bool {
        self.cancel
            .subscribe()
            .same_channel(&other.cancel.subscribe())
    }

    /// The reason the call is cancelled, when it is.
    pub(crate) fn reason(&self) -> Option<CancelReason> {
        *self.cancel.borrow()
    }

    /// Wait until the call is cancelled and return the first reason.
    pub(crate) async fn cancelled(&self) -> CancelReason {
        let mut receiver = self.cancel.subscribe();
        loop {
            if let Some(reason) = *receiver.borrow_and_update() {
                return reason;
            }
            if receiver.changed().await.is_err() {
                return CancelReason::CallerDisconnected;
            }
        }
    }
}

/// The structured timeout/cancel answer a target returns for a call whose deadline expired or
/// whose caller cancelled it.
///
/// A `tools/call` gets MCP's `isError` tool result (the shape common clients render) with the same
/// facts in `structuredContent`; every other request gets a JSON-RPC error whose `data` carries
/// `code` (`timeout`/`cancelled`), `trace`, `cause`, `target`, `may_have_run` and any `extra` (for
/// `runs.exec`: the run id and whether the process group was killed).
pub(crate) fn cancelled_answer(
    request: &Value,
    tool: Option<&str>,
    trace: Option<&str>,
    target: &str,
    reason: CancelReason,
    may_have_run: bool,
    extra: Value,
) -> Value {
    let id = request.get("id").cloned().unwrap_or(Value::Null);
    let code = reason.code();
    let cause = reason.cause();
    let text = match (tool, reason, may_have_run) {
        (Some(tool), CancelReason::Deadline, true) => format!(
            "{tool} on {target} exceeded its target deadline ({cause}); the tool may have run and \
             was cancelled where supported. Check {target}'s Activity before retrying."
        ),
        (Some(tool), CancelReason::Deadline, false) => format!(
            "{tool} on {target} did not start: the target deadline ({cause}) had already passed \
             when the call arrived. Retry."
        ),
        (Some(tool), _, true) => format!(
            "{tool} on {target} was cancelled before it answered ({cause}); the tool may have run \
             and was cancelled where supported. Check {target}'s Activity before retrying."
        ),
        (Some(tool), _, false) => format!(
            "{tool} on {target} did not run: the call was cancelled before it started ({cause})."
        ),
        (None, CancelReason::Deadline, _) => format!(
            "the request to {target} did not finish within its target deadline ({cause}); retry in \
             about 1 second."
        ),
        (None, _, _) => format!(
            "the request to {target} was cancelled before it answered ({cause}); retry in about 1 \
             second."
        ),
    };
    let mut data = serde_json::json!({
        "code": code,
        "cause": cause,
        "trace": trace,
        "target": target,
        "may_have_run": may_have_run,
        "retryable": reason == CancelReason::Deadline,
    });
    if let Some(tool) = tool {
        data["tool"] = serde_json::json!(tool);
    }
    if let (Some(map), Some(extra)) = (data.as_object_mut(), extra.as_object()) {
        for (key, value) in extra {
            map.insert(key.clone(), value.clone());
        }
    }
    if tool.is_some() {
        serde_json::json!({
            "jsonrpc": "2.0",
            "id": id,
            "result": {
                "content": [{ "type": "text", "text": text }],
                "isError": true,
                "structuredContent": data,
            },
        })
    } else {
        serde_json::json!({
            "jsonrpc": "2.0",
            "id": id,
            "error": {
                "code": -32000,
                "message": text,
                "data": data,
            },
        })
    }
}

#[cfg(test)]
pub(crate) mod tests {
    pub(crate) use super::helpers::tests::*;
}
