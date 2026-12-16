//! The Inner writers: audit lines and denials.
//!
//! Split from the parent `http.rs`; the methods are `pub(super)` where a sibling
//! route module calls them, and private where only this module does.

use std::net::IpAddr;

use axum::http::{HeaderMap, StatusCode};
use serde_json::json;

use crate::audit::Caller;
use crate::denials::CredentialFacts;

use super::ApiError;
use super::{AuditFacts, Inner};

impl Inner {
    /// Write one audit line for an action that succeeded.
    ///
    /// `pub(crate)` so the transitional test seeding seam (`crate::testing`) records the same
    /// audit facts the removed control handlers recorded.
    pub(crate) async fn record(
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

    /// Write one audit line, naming the tool when the action was a `tools/call` and the permanent
    /// token when one authenticated it. `token_id` is the record's id, never the secret.
    async fn record_tool(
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
            status: error.status(),
            detail: Some(error.code()),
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
        let detail = error.code();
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
    /// The header is read again here, on the failure path only. The presented value is hashed and
    /// dropped:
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
    async fn record_denial(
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
                    status: error.status().as_u16(),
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
