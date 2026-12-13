//! The recording half of `impl Inner`: the audit lines, live call events and denial-log
//! rows every route writes when an action succeeds or is refused.
//!
//! Split from `http.rs` as one contiguous `impl Inner` block: the audit writers
//! (`record` .. `record_tool`), the live-call publishing the proxy announces with
//! (`publish_call` .. `finish_call`), and the refusal writers (`deny` .. `record_denial`).
//! The methods are `pub(super)` because the route modules in `http` call them on `AppState`;
//! `http/identity.rs` is the identity half of the same impl.

use std::net::IpAddr;

use axum::http::{HeaderMap, StatusCode};
use serde_json::{json, Value};

use super::calls::{AuditFacts, LiveCall, RunningCall};
use super::{ApiError, Inner};
use crate::audit::Caller;
use crate::denials::CredentialFacts;

impl Inner {
    /// Write one audit line for an action that succeeded.
    pub(super) async fn record(
        &self,
        kind: &'static str,
        device_id: Option<&str>,
        status: StatusCode,
        detail: Option<&str>,
    ) {
        self.record_tool(kind, device_id, status, detail, None, None)
            .await;
    }

    /// Write one audit line from named facts, so the interchangeable `Option`s cannot be transposed.
    pub(super) async fn record_facts(&self, facts: AuditFacts<'_>) {
        let ts_ms = (self.now)();
        self.audit
            .append(&crate::audit::Entry {
                ts_ms,
                kind: facts.kind,
                device_id: facts.device_id,
                status: facts.status.as_u16(),
                detail: facts.detail,
                tool: facts.tool,
                token_id: facts.token_id,
                caller: facts.caller,
                trace: facts.trace,
                txn: facts.txn,
                machine_seq: facts.machine_seq,
                actor: None,
            })
            .await;
        // A call's live event is published by the proxy, which has the call's arguments; everything
        // else (a grant, a token, a refusal) is described from what this line already holds. These
        // events are live too: a row a page just watched arrive is not a row read back from the
        // audit file, even when the tool behind it has no evidence to show. A `poll` line is the
        // exception: the console's own retry is not work to watch, so it stays in the file (the
        // Activity Table draws it) and never arrives as a live event.
        if facts.kind != "mcp" && facts.kind != "poll" {
            let mut event = json!({
                "ts_ms": ts_ms,
                "kind": facts.kind,
                "status": facts.status.as_u16(),
                "live": true,
            });
            if let Some(device_id) = facts.device_id {
                event["device_id"] = json!(device_id);
            }
            if let Some(tool) = facts.tool {
                event["tool"] = json!(tool);
            }
            if let Some(trace) = facts.trace {
                event["trace"] = json!(trace);
            }
            if let Some(txn) = facts.txn {
                event["txn"] = json!(txn);
            }
            if let Some(machine_seq) = facts.machine_seq {
                event["machine_seq"] = json!(machine_seq);
            }
            if let Some(detail) = facts.detail {
                event["detail"] = json!(detail);
            }
            if let Some(caller) = facts.caller {
                event["caller"] = json!(caller);
            }
            if let Some(token_id) = facts.token_id {
                event["token_id"] = json!(token_id);
            }
            let sentence = crate::activity::line_sentence(&event);
            event["sentence"] = json!(sentence);
            self.audit.publish(event);
        }
    }

    /// Publish one proxied call to the live stream: the sentence, the tool, the device, the outcome,
    /// why it failed, how long the device took, whether the console or a client made the call, the
    /// token record when one authenticated it, and the trace both records are joined by. The newest
    /// rows are these events, so a field the audit line has and the event lacks disappears exactly
    /// where the page reads first.
    pub(super) fn publish_call(&self, call: LiveCall<'_>) {
        let mut event = json!({
            "ts_ms": (self.now)(),
            "kind": "mcp",
            "status": call.status.as_u16(),
            "ok": call.ok,
            "live": true,
            "ms": call.ms,
            "sentence": call.sentence,
            "caller": call.caller,
        });
        if let Some(device_id) = call.device_id {
            event["device_id"] = json!(device_id);
        }
        if let Some(tool) = call.tool {
            event["tool"] = json!(tool);
        }
        if let Some(token_id) = call.token_id {
            event["token_id"] = json!(token_id);
        }
        if let Some(trace) = call.trace {
            event["trace"] = json!(trace);
        }
        if let Some(txn) = call.txn {
            event["txn"] = json!(txn);
        }
        if let Some(machine_seq) = call.machine_seq {
            event["machine_seq"] = json!(machine_seq);
        }
        if !call.detail.is_empty() {
            event["detail"] = json!(call.detail);
        }
        if let Some(evidence) = call.evidence {
            event["evidence"] = evidence;
        }
        // Additive run verdict: no existing key is touched, and a frame that is not a run carries
        // neither field. The page reads these beside `ok`, which remains the transport fact.
        if let Some(error_kind) = call.error_kind {
            event["error_kind"] = json!(error_kind);
        }
        if let Some(outcome) = call.outcome {
            event["outcome"] = json!(outcome);
        }
        self.audit.publish(event);
    }

    /// Publish one finished call unless it was the console's own poll.
    ///
    /// A poll is the console reading the screen it already shows: the record keeps only its failure,
    /// and even that is not work to watch live. Every ordinary call takes [`Inner::publish_call`].
    pub(super) fn publish_work(&self, poll: bool, call: LiveCall<'_>) {
        if !poll {
            self.publish_call(call);
        }
    }

    /// Announce one proxied call on the live stream, before the wait for the device.
    ///
    /// **THIS IS NOT AN AUDIT LINE.** The frame goes to [`Audit::publish`], which only broadcasts;
    /// nothing is appended to the file, because a call that has not finished is not a record. The
    /// returned guard clears it however the wait ends.
    ///
    /// The evidence and token travel with the announcement because the page scopes a running call by
    /// `evidence.session` and names its actor from the caller/token. The evidence is the proxy's own
    /// bounded argument object, built before the wait, so it never carries the device's answer.
    pub(super) fn start_call(
        &self,
        caller: Caller,
        device_id: Option<&str>,
        tool: &str,
        evidence: Option<&Value>,
        token_id: Option<&str>,
    ) -> RunningCall<'_> {
        let started = self.running.start(
            (self.now)(),
            caller,
            device_id,
            tool,
            evidence.cloned(),
            token_id,
        );
        self.audit.publish(json!({
            "started": started.value(),
            "caller": caller,
        }));
        RunningCall {
            app: self,
            id: started.id().to_owned(),
        }
    }

    /// Publish a call's clear and forget it. The snapshot must stop naming the call too, or a page
    /// that reconnects would keep a phantom from the registry's copy.
    pub(super) fn finish_call(&self, id: &str) {
        self.running.finish(id);
        self.audit.publish(json!({ "finished": { "id": id } }));
    }

    /// Write one audit line, naming the tool when the action was a `tools/call` and the permanent
    /// token when one authenticated it. `token_id` is the record's id, never the secret.
    pub(super) async fn record_tool(
        &self,
        kind: &'static str,
        device_id: Option<&str>,
        status: StatusCode,
        detail: Option<&str>,
        tool: Option<&str>,
        token_id: Option<&str>,
    ) {
        self.record_facts(AuditFacts {
            kind,
            device_id,
            status,
            detail,
            tool,
            token_id,
            caller: None,
            trace: None,
            txn: None,
            machine_seq: None,
        })
        .await;
    }

    /// Audit an **authenticated** refusal as `denied` and hand the error back.
    pub(super) async fn deny(&self, device_id: Option<&str>, error: ApiError) -> ApiError {
        self.deny_from(None, device_id, error).await
    }

    /// [`Inner::deny`] for a route that knows the refusal's audience.
    ///
    /// `None` is an operator action (a grant, a token, a sign-in) or a line older than the field; the
    /// page treats both as "not an AI client's call", never as one.
    pub(super) async fn deny_from(
        &self,
        caller: Option<Caller>,
        device_id: Option<&str>,
        error: ApiError,
    ) -> ApiError {
        self.record_facts(AuditFacts {
            kind: "denied",
            device_id,
            status: error.status,
            detail: Some(error.code),
            tool: None,
            token_id: None,
            caller,
            trace: None,
            txn: None,
            machine_seq: None,
        })
        .await;
        error
    }

    /// Record an **unauthenticated** refusal in the denial log and hand the error back.
    ///
    /// These never reach `audit.jsonl`: a caller with no credential must not be able to rotate the
    /// operator's audit history away, so the denial log is a separate, rate-limited file.
    pub(super) async fn refuse(&self, device_id: Option<&str>, error: ApiError) -> ApiError {
        let detail = error.code;
        self.refuse_as(device_id, error, detail).await
    }

    /// Record an unauthenticated refusal with a reason more specific than its wire code.
    ///
    /// The wire deliberately gives every bad credential `unauthorized`; the denial log is where the
    /// difference ("bad operator token" versus a missing session) is worth keeping.
    pub(super) async fn refuse_as(
        &self,
        device_id: Option<&str>,
        error: ApiError,
        detail: &'static str,
    ) -> ApiError {
        self.record_denial(device_id, error, detail, None).await
    }

    /// [`Self::refuse_as`] with the denial log's attribution filled in: the route, the peer, and
    /// a one-way fingerprint of the presented credential.
    ///
    /// The header is read again here, on the failure path only, exactly as
    /// [`crate::mcp::bearer_problem`] already does. The presented value is hashed and dropped:
    /// only eight hex characters of the digest and a length class reach the line.
    pub(super) async fn refuse_attributed(
        &self,
        headers: &HeaderMap,
        route: &str,
        peer: Option<IpAddr>,
        device_id: Option<&str>,
        error: ApiError,
        detail: &'static str,
    ) -> ApiError {
        let presented = crate::mcp::bearer_value(headers);
        let facts = CredentialFacts {
            credential_fp: presented.map(|value| crate::tokens::hash_token(value)[..8].to_owned()),
            credential_len: presented.map(|value| crate::denials::length_class(value.len())),
            route: route.to_owned(),
            source: peer.map(|address| address.to_string()),
        };
        self.record_denial(device_id, error, detail, Some(&facts))
            .await
    }

    /// The one writer both refusal helpers share.
    pub(super) async fn record_denial(
        &self,
        device_id: Option<&str>,
        error: ApiError,
        detail: &'static str,
        credential: Option<&CredentialFacts>,
    ) -> ApiError {
        self.denials
            .append_attributed(
                &crate::audit::Entry {
                    ts_ms: (self.now)(),
                    kind: "denied",
                    device_id,
                    status: error.status.as_u16(),
                    detail: Some(detail),
                    tool: None,
                    token_id: None,
                    caller: None,
                    trace: None,
                    txn: None,
                    machine_seq: None,
                    actor: None,
                },
                credential,
            )
            .await;
        error
    }
}
