//! The single-call path: policy, transaction gate, audit pair, capability, answer.
//!
//! Extracted from `mcp/dispatch.rs` (the execution half of seam group G15, plus the small
//! helpers the split grew). `execute_call` stays `pub(super)` because the frame router in
//! `dispatch` calls it; every helper here is private to this module.

use rmcp::model::CallToolResult;
use serde_json::{json, Map, Value};
use summrise_core::grant::CLOCK_SKEW_MS;
use summrise_core::{
    authorize, registry, ApprovalState, Ctx, Decision, Holder, RowKind, SessionRef, Subject,
    ToolCall, TxnId, TxnPolicy, WORKING_TXN_ARG,
};

#[cfg(test)]
use super::record_authorize_call;
use super::refusal::{RefusalCheck, RefusalKey, RefusalRecord};
use super::{
    alias_target, rate_limited_data, rate_limited_message, row_kind_name, summarize_args, Arrival,
    AuditIdentity, CallFailure, Caller, DeviceServer, RefusalFacts, TxnResolution,
};
use crate::remote::CallControl;

/// The per-call fields every audit row repeats.
#[derive(Clone, Copy)]
pub(super) struct CallAudit<'a> {
    pub(super) id: u64,
    pub(super) name: &'a str,
    pub(super) arrival: Arrival,
    pub(super) peer: Option<&'a str>,
    pub(super) token_id: Option<&'a str>,
    pub(super) args_summary: Option<&'a str>,
    pub(super) trace: &'a str,
    /// The authenticated holder this call is bound to (O9): the ownership check and the refusal
    /// limiter read it, never a value from the wire.
    pub(super) holder: &'a Holder,
    /// The additive O9 audit facts (holder, caller, credential, session, scope, trace join key).
    pub(super) identity: AuditIdentity<'a>,
    /// The call's start on the device clock, for `duration_ms` on the end row.
    pub(super) started_ms: i64,
}

/// A gate's refusal answer: the tool answer and the audit sequence it was written at.
///
/// Boxed because [`CallToolResult`] is large: a gate returns this as its error variant, and an
/// unboxed pair puts that size on every success path's frame too (`clippy::result_large_err`).
type GateAnswer = (Result<CallToolResult, CallFailure>, Option<u64>);

/// What one pre-dispatch denial produced: an audited pair, or a `rate_limited` answer with no
/// per-call audit pair (O9 refusal storm control).
enum Denial {
    Audited(Option<u64>),
    RateLimited(String, Value),
}

impl Denial {
    /// The refusal answer for a gate whose ordinary failure is `ordinary`.
    fn into_answer(self, ordinary: CallFailure) -> Box<GateAnswer> {
        match self {
            Denial::Audited(seq) => Box::new((Err(ordinary), seq)),
            Denial::RateLimited(message, data) => {
                Box::new((Err(CallFailure::RefusedNamed(message, data)), None))
            }
        }
    }
}

/// The safe attribution a limiter aggregate row carries.
pub(super) fn refusal_facts(identity: &AuditIdentity<'_>) -> RefusalFacts {
    RefusalFacts {
        holder_kind: identity.holder_kind.unwrap_or("unknown"),
        holder_id: identity.holder_id.unwrap_or("").to_owned(),
        caller_device_id: identity.caller_device_id.map(str::to_owned),
    }
}

impl DeviceServer {
    pub(super) async fn execute_call(
        &self,
        name: &str,
        mut arguments: Map<String, Value>,
        caller: Caller<'_>,
        control: Option<CallControl>,
    ) -> (Result<CallToolResult, CallFailure>, Option<u64>) {
        let name = self.resolve_tool_name(name);
        let now_ms = crate::http::now_ms();
        let id = self.next_call_id();
        let arrival = caller.arrival();
        // Derived once per call, from the authenticated caller: the session it opens and any claim
        // it writes carry this door, and no later step can substitute another.
        let holder = caller.holder();
        let peer = caller.peer();
        let args_summary = summarize_args(name, &arguments);
        let args_summary = args_summary.as_deref();
        let action = arguments
            .get("action")
            .and_then(Value::as_str)
            .map(str::to_owned);
        // The trace the journal's pair carries: the console's own when its frame named one, so the
        // device journal and the console's audit line join on it — otherwise this device's, unique
        // per call and per process. It is minted before the first event, so a lost second half
        // still leaves a started event a reader can name.
        let trace = match caller.trace() {
            Some(trace) if !trace.is_empty() => trace.to_owned(),
            _ => format!("call-{id}"),
        };
        let subject = caller.subject();
        // O9: the audit identity, derived once from the authenticated caller. `token_id` keeps its
        // legacy meaning (the permanent token record id, when one authenticated the call); the
        // holder/caller/credential/session/scope facts are additive and safe to log.
        let credential = caller.credential(&holder);
        let holder_id = credential.holder_id;
        let credential_id = credential.credential_id;
        let caller_device_id = credential.caller_device_id;
        let token_id = credential.token_id;
        let named_session = registry::session_arg(name)
            .and_then(|argument| arguments.get(argument))
            .and_then(Value::as_str)
            .map(str::to_owned);
        let identity = AuditIdentity {
            tool: Some(name),
            call: Some(&trace),
            holder_kind: Some(credential.holder_kind),
            holder_id: Some(&holder_id),
            caller_device_id: caller_device_id.as_deref(),
            credential_kind: Some(credential.credential_kind),
            credential_id: Some(&credential_id),
            session: named_session.as_deref(),
            scope: Some(credential.scope),
            task_id: None,
            plan_step: None,
            client_name: None,
            client_version: None,
        };
        // The per-call fields every audit row below repeats, gathered once.
        let call_audit = CallAudit {
            id,
            name,
            arrival,
            peer,
            token_id: token_id.as_deref(),
            args_summary,
            trace: &trace,
            holder: &holder,
            identity,
            started_ms: now_ms,
        };
        // O9 refusal storm control: a caller that already spent its refusal budget for this tool
        // is answered `rate_limited` immediately, without dispatching or writing a per-call audit
        // pair; the suppressed refusal is folded into a bounded aggregate row instead. A caller
        // that has not been refused this heavily is always allowed through.
        let refusal_key = RefusalKey::for_holder(&holder, name);
        match self.refusals.check(&refusal_key, now_ms) {
            RefusalCheck::Allow { aggregates } => {
                self.audit_refusal_aggregates(name, aggregates).await;
            }
            RefusalCheck::RateLimited {
                retry_after_ms,
                aggregates,
            } => {
                self.audit_refusal_aggregates(name, aggregates).await;
                let facts = refusal_facts(&identity);
                return (
                    Err(CallFailure::RefusedNamed(
                        rate_limited_message(name, retry_after_ms),
                        rate_limited_data(name, retry_after_ms, &facts),
                    )),
                    None,
                );
            }
        }
        // **RESOLUTION COMES BEFORE `authorize`.** The explicit argument, the named session's
        // working transaction and the caller's device-scope transaction are looked up first, so a
        // call the grant denies, a call the gate refuses and a call that never reaches a capability
        // all carry the same transaction on their audit row and count as a refusal of it. A lookup
        // refuses nothing yet; the policy gate below decides.
        let (resolution, subject) = match self
            .resolve_gate(&call_audit, &arguments, &holder, action.as_deref(), subject)
            .await
        {
            Ok(gated) => gated,
            Err(answer) => return *answer,
        };
        // §4.2: every call is a pair, and the started half is written before anything can have a
        // side effect. A crash between the halves leaves a started event with no outcome, which is
        // the honest record of a call whose answer was never written.
        let _started = self.publish_call_event(
            "call.started",
            &trace,
            subject.clone(),
            json!({
                "tool": name,
                "door": arrival.as_str(),
                "txn": resolution.carried.as_ref().map(TxnId::as_str),
                "row_kind": row_kind_name(RowKind::of_row(name, action.as_deref(), "call.started")),
            }),
        );

        let subject = match self
            .authorize_gate(&call_audit, caller, &resolution, now_ms, subject)
            .await
        {
            Ok(subject) => subject,
            Err(answer) => return *answer,
        };

        // The policy gate: a Required tool needs a working transaction of the right scope. The
        // refusal carries the resolved candidate and counts against it, exactly like an
        // authorization denial, so a call refused for its transaction is still in the receipt.
        let (admitted, subject) = match self
            .admit_gate(&call_audit, &resolution, &holder, subject)
            .await
        {
            Ok(gated) => gated,
            Err(answer) => return *answer,
        };
        // The gate's argument is not the tool's: the capability's parser never sees it. Required
        // calls carry it for the gate; exempt journal reads also strip an old console's stray tag.
        // `txn.commit`/`txn.abort` are neither, so their own record argument reaches the capability.
        if resolution.policy == TxnPolicy::Required
            || matches!(name, "journal.get" | "journal.read" | "journal.day")
        {
            arguments.remove(WORKING_TXN_ARG);
        }
        // The purpose `txn.begin`'s live event carries is the caller's claim; the capability's
        // answer holds the id and the snapshot, not the purpose. Capture it before dispatch.
        let purpose = (name == "txn.begin")
            .then(|| {
                arguments
                    .get("purpose")
                    .and_then(Value::as_str)
                    .map(str::to_owned)
            })
            .flatten();

        // I1: the authorization line is on disk before the capability can touch anything. If the
        // session is closed or the process stops between here and the `end` line, the begin line is
        // what the audit keeps; it says the call was allowed, not that it failed. An unwritable log
        // refuses the call before dispatch: no side effect runs without its authorization line.
        let subject = match self
            .audit_gate(
                &call_audit,
                now_ms,
                &resolution,
                &admitted,
                action.as_deref(),
                subject,
            )
            .await
        {
            Ok(subject) => subject,
            Err(answer) => return *answer,
        };

        let session = admitted
            .as_ref()
            .and_then(|id| self.txns.get(id))
            .and_then(|txn| txn.session().map(|session| session.as_str().to_owned()));
        // The baseline key is the carried transaction's WORK session, never `session` above (the
        // terminal session). Keying by the terminal session would let one work session read another
        // work session's pre-write bytes; `work_session()` is the only identity that cannot cross.
        let work_session = admitted
            .as_ref()
            .and_then(|id| self.txns.get(id))
            .and_then(|txn| txn.work_session().map(|id| id.as_str().to_owned()));
        let result = self
            .invoke(
                name,
                arguments,
                &holder,
                session.clone(),
                work_session,
                None,
                None,
                &trace,
                subject.as_ref(),
                control.as_ref(),
            )
            .await;
        self.finish_invocation(
            &call_audit,
            result,
            session.as_deref(),
            &resolution,
            &admitted,
            action.as_deref(),
            purpose.as_deref(),
            subject,
        )
        .await
    }

    /// Resolve the call's transaction, or refuse the call when the lookup itself fails: the
    /// started half and the denial pair are written here, and the refusal is the answer.
    async fn resolve_gate(
        &self,
        audit: &CallAudit<'_>,
        arguments: &Map<String, Value>,
        holder: &Holder,
        action: Option<&str>,
        subject: Option<Value>,
    ) -> Result<(TxnResolution, Option<Value>), Box<GateAnswer>> {
        let CallAudit {
            name,
            arrival,
            trace,
            ..
        } = *audit;
        match self.resolve_txn(name, arguments, holder) {
            Ok(resolution) => Ok((resolution, subject)),
            Err((kind, message)) => {
                let _started = self.publish_call_event(
                    "call.started",
                    trace,
                    subject.clone(),
                    json!({
                        "tool": name,
                        "door": arrival.as_str(),
                        "txn": Value::Null,
                        "row_kind": row_kind_name(RowKind::of_row(name, action, "call.started")),
                    }),
                );
                let denial = self.deny(audit, "deny", kind, None, None, subject).await;
                Err(denial.into_answer(CallFailure::Refused(message)))
            }
        }
    }

    /// Admit the resolved transaction candidate, or refuse the call when it is not a working
    /// transaction of the right scope: the denial pair is written here, and the refusal is the answer.
    async fn admit_gate(
        &self,
        audit: &CallAudit<'_>,
        resolution: &TxnResolution,
        holder: &Holder,
        subject: Option<Value>,
    ) -> Result<(Option<TxnId>, Option<Value>), Box<GateAnswer>> {
        let CallAudit { name, .. } = *audit;
        match self.admit_txn(name, resolution, holder) {
            Ok(admitted) => Ok((admitted, subject)),
            Err((kind, message)) => {
                let denial = self
                    .deny(
                        audit,
                        "deny",
                        kind,
                        resolution.counted.as_ref(),
                        resolution.carried.as_ref(),
                        subject,
                    )
                    .await;
                Err(denial.into_answer(CallFailure::Refused(message)))
            }
        }
    }

    /// Decide whether the call may run: resolve the tool's destructive flag, denying a name the
    /// device does not offer, then run `authorize`, denying or asking approval. Each refusal
    /// writes its denial pair here and is returned as the answer.
    async fn authorize_gate(
        &self,
        audit: &CallAudit<'_>,
        caller: Caller<'_>,
        resolution: &TxnResolution,
        now_ms: i64,
        subject: Option<Value>,
    ) -> Result<Option<Value>, Box<GateAnswer>> {
        let CallAudit { name, arrival, .. } = *audit;
        // A built-in's flag is the registry's; a plugin tool's is the flag its running plugin
        // advertises. `None` from both is a name the device does not offer, and a name it does not
        // offer is denied before any capability runs.
        let destructive = match registry::is_destructive(name) {
            Some(destructive) => destructive,
            None => match self.plugin_tool_destructive(name) {
                Some(destructive) => destructive,
                None => {
                    let message = format!("unknown tool: {name}");
                    let denial = self
                        .deny(
                            audit,
                            "deny",
                            "unknown_tool",
                            resolution.counted.as_ref(),
                            resolution.carried.as_ref(),
                            subject,
                        )
                        .await;
                    return Err(denial.into_answer(CallFailure::Arguments(message)));
                }
            },
        };

        let policy = Self::caller_grant(caller);
        let context = Self::caller_context(caller, &policy, arrival, now_ms);
        let call = ToolCall::new(name.to_owned(), destructive);
        #[cfg(test)]
        record_authorize_call();
        match authorize(&context, &call) {
            Decision::Allow => {}
            Decision::Deny { reason } => {
                let detail = reason.to_string();
                let denial = self
                    .deny(
                        audit,
                        "deny",
                        "denied",
                        resolution.counted.as_ref(),
                        resolution.carried.as_ref(),
                        subject,
                    )
                    .await;
                return Err(denial.into_answer(CallFailure::Denied(detail)));
            }
            Decision::Ask { prompt } => {
                let denial = self
                    .deny(
                        audit,
                        "ask",
                        "approval_required",
                        resolution.counted.as_ref(),
                        resolution.carried.as_ref(),
                        subject,
                    )
                    .await;
                let prompt = Self::approval_prompt(caller, prompt);
                return Err(denial.into_answer(CallFailure::Approval(prompt)));
            }
        }
        Ok(subject)
    }

    /// Write the authorization line before the capability runs and refuse the call when the log
    /// is unwritable: the refusal is the answer. The admitted transaction is touched only after
    /// the line is on disk. Threads the subject back on success.
    async fn audit_gate(
        &self,
        audit: &CallAudit<'_>,
        now_ms: i64,
        resolution: &TxnResolution,
        admitted: &Option<TxnId>,
        action: Option<&str>,
        subject: Option<Value>,
    ) -> Result<Option<Value>, Box<GateAnswer>> {
        let CallAudit {
            id,
            name,
            arrival,
            peer,
            token_id,
            args_summary,
            trace,
            identity,
            ..
        } = *audit;
        // The trace join key is on both halves; when the call names no session but rides a
        // session-bound transaction, the end row and begin row both carry the transaction's
        // session so an operator can join the call to the session it worked on.
        let carried_session: Option<String> = resolution
            .carried
            .as_ref()
            .and_then(|txn| self.txns.get(txn))
            .and_then(|txn| txn.session().map(|session| session.as_str().to_owned()));
        let mut begin_identity = identity;
        if begin_identity.session.is_none() {
            begin_identity.session = carried_session
                .as_deref()
                .or_else(|| resolution.session.as_ref().map(SessionRef::as_str));
        }
        if !self
            .audit_begin_enriched(
                id,
                now_ms,
                name,
                "allow",
                arrival,
                peer,
                token_id,
                args_summary,
                resolution.carried.as_ref(),
                Some(trace),
                resolution.policy == TxnPolicy::Bootstrap,
                &begin_identity,
            )
            .await
        {
            return Err(Box::new(
                self.refuse_unwritable_audit(
                    name,
                    action,
                    arrival,
                    trace,
                    subject,
                    resolution.carried.as_ref(),
                    admitted.as_ref(),
                )
                .await,
            ));
        }
        if let Some(txn) = admitted {
            self.txns.touch(txn, crate::http::now_ms());
            self.txns.record_call(txn);
        }
        Ok(subject)
    }

    /// **A STABLE ALIAS IS THE SAME TOOL.** A harness registers a dotted MCP name under a
    /// normalized name plus a hash (`runs_exec_<12 hex>`); the underscore form is advertised
    /// beside it, and this is where it becomes the registry's own name. An exact name always
    /// wins, and an unknown name is left alone so the ordinary unknown-tool refusal answers it.
    fn resolve_tool_name<'a>(&self, name: &'a str) -> &'a str {
        if self.plugins.destructive(name).is_some() {
            name
        } else {
            alias_target(name).unwrap_or(name)
        }
    }

    /// The policy grant a caller's credentials stand for.
    ///
    /// It is built here, beside the `Ctx` that borrows it, so the signed wire type is never
    /// mistaken for the decision's narrow view of it.
    fn caller_grant(caller: Caller<'_>) -> Option<summrise_core::Grant> {
        match caller {
            Caller::Owner => None,
            Caller::Granted { grant, .. } => Some(summrise_core::Grant::from(grant)),
            // The token record is the permission; the device's view of it is the same `Grant` shape
            // `authorize` already reads, without a signature to verify because the console's
            // authenticated channel carried it. The expiry is the console's to enforce: a token has
            // no console-side frame deadline, and the device has no clock for it.
            Caller::Console {
                scopes,
                allow_destructive,
                ..
            } => Some(summrise_core::Grant {
                tool_patterns: scopes.to_vec(),
                expires_at_ms: i64::MAX,
                auto_for_destructive: allow_destructive,
            }),
            // The direct path verified the signed page grant or fleet token; the exact tool scope
            // and destructive consent it admitted feed the same `authorize` rules as any credential.
            Caller::Direct {
                scopes,
                allow_destructive,
                ..
            } => Some(summrise_core::Grant {
                tool_patterns: scopes.to_vec(),
                expires_at_ms: i64::MAX,
                auto_for_destructive: allow_destructive,
            }),
            // The verification pass already checked the signed facts. One synthesized grant feeds
            // the same `authorize` rules 2-4 every other credential uses; there is no second gate.
            Caller::Principal { principal, .. } => Some(summrise_core::Grant {
                tool_patterns: vec!["*".to_owned()],
                expires_at_ms: i64::try_from(principal.expires_at_ms).unwrap_or(i64::MAX),
                auto_for_destructive: principal.allow_destructive,
            }),
        }
    }

    /// The `authorize` context one caller presents, borrowing the policy grant it carries.
    fn caller_context<'a>(
        caller: Caller<'_>,
        policy: &'a Option<summrise_core::Grant>,
        arrival: Arrival,
        now_ms: i64,
    ) -> Ctx<'a> {
        match caller {
            Caller::Owner => Ctx {
                subject: Subject::Owner,
                grant: None,
                transport: arrival.transport(),
                approval: ApprovalState::NotRequired,
                now_ms,
            },
            Caller::Granted { grant, .. } => Ctx {
                subject: Subject::Key {
                    // `authorize` reads the grant, not this. The id is the honest name of the door
                    // the call came through, so a surface that renders the subject cannot report a
                    // mesh peer as the console.
                    id: arrival.as_str().to_owned(),
                    scopes: grant.tools.clone(),
                },
                grant: policy.as_ref(),
                transport: arrival.transport(),
                approval: ApprovalState::NotRequired,
                now_ms: now_ms.saturating_sub(CLOCK_SKEW_MS),
            },
            Caller::Console {
                token_id, scopes, ..
            } => Ctx {
                subject: Subject::Key {
                    id: (*token_id).to_owned(),
                    scopes: scopes.to_vec(),
                },
                grant: policy.as_ref(),
                transport: arrival.transport(),
                approval: ApprovalState::NotRequired,
                now_ms: now_ms.saturating_sub(CLOCK_SKEW_MS),
            },
            Caller::Direct { holder, scopes, .. } => Ctx {
                subject: Subject::Key {
                    id: holder.identity(),
                    scopes: scopes.to_vec(),
                },
                grant: policy.as_ref(),
                transport: arrival.transport(),
                approval: ApprovalState::NotRequired,
                now_ms: now_ms.saturating_sub(CLOCK_SKEW_MS),
            },
            Caller::Principal { principal, .. } => Ctx {
                subject: Subject::Key {
                    id: principal.principal.clone(),
                    scopes: principal
                        .services
                        .as_ref()
                        .map(|services| {
                            services
                                .iter()
                                .map(|service| service.as_str().to_owned())
                                .collect()
                        })
                        .unwrap_or_default(),
                },
                grant: policy.as_ref(),
                transport: arrival.transport(),
                approval: ApprovalState::NotRequired,
                now_ms: now_ms.saturating_sub(CLOCK_SKEW_MS),
            },
        }
    }

    /// The approval refusal as the sentence the caller can act on.
    ///
    /// Through the console there is no interactive approval yet, so the only way to consent is the
    /// signature. Say that in the refusal rather than leaving the operator with a prompt no surface
    /// can answer.
    fn approval_prompt(caller: Caller<'_>, prompt: String) -> String {
        match caller {
            Caller::Granted { .. } => format!(
                "{prompt}; this grant did not consent to destructive tools, so mint a \
                 grant with allow_destructive=true"
            ),
            Caller::Console { .. } => format!(
                "{prompt}; this token did not consent to destructive tools, so mark it \
                 allow_destructive"
            ),
            Caller::Direct { .. } => format!(
                "{prompt}; this caller credential did not consent to destructive tools, so \
                 allow destructive tools for it (page policy or the token's allow_destructive)"
            ),
            Caller::Principal { .. } => format!(
                "{prompt}; this assertion did not consent to destructive tools, so mint \
                 one with allow_destructive=true"
            ),
            Caller::Owner => prompt,
        }
    }

    /// The journal row a denied call publishes: closed-set facts, never an argument value.
    pub(super) fn denied_payload(
        name: &str,
        action: Option<&str>,
        arrival: Arrival,
        kind: &str,
        txn: Option<&TxnId>,
    ) -> Value {
        json!({
            "tool": name,
            "door": arrival.as_str(),
            "ok": false,
            "reason": kind,
            "txn": txn.map(TxnId::as_str),
            "row_kind": row_kind_name(RowKind::of_row(name, action, "call.denied")),
        })
    }

    /// Write the refusal pair for a call that never reached its capability.
    async fn deny(
        &self,
        audit: &CallAudit<'_>,
        decision: &str,
        kind: &'static str,
        counted: Option<&TxnId>,
        carried: Option<&TxnId>,
        subject: Option<Value>,
    ) -> Denial {
        // O9 refusal storm control: count the refusal against this caller+tool. Within budget the
        // real refusal is answered and audited; over budget it becomes one `rate_limited` answer
        // with no per-call pair (the suppressed storm is folded into aggregate rows).
        let key = RefusalKey::for_holder(audit.holder, audit.name);
        let facts = refusal_facts(&audit.identity);
        let now_ms = crate::http::now_ms();
        match self.refusals.record_refusal(
            &key,
            kind,
            facts.clone(),
            audit.identity.scope.unwrap_or("local"),
            now_ms,
        ) {
            RefusalRecord::Audited { aggregates } => {
                self.audit_refusal_aggregates(audit.name, aggregates).await;
                let seq = self
                    .audit_denial(
                        audit.id,
                        audit.name,
                        decision,
                        kind,
                        audit.arrival,
                        audit.peer,
                        audit.token_id,
                        audit.args_summary,
                        counted,
                        carried,
                        audit.trace,
                        subject,
                        &audit.identity,
                        audit.started_ms,
                    )
                    .await;
                Denial::Audited(seq)
            }
            RefusalRecord::RateLimited {
                retry_after_ms,
                aggregates,
            } => {
                self.audit_refusal_aggregates(audit.name, aggregates).await;
                Denial::RateLimited(
                    rate_limited_message(audit.name, retry_after_ms),
                    rate_limited_data(audit.name, retry_after_ms, &facts),
                )
            }
        }
    }

    /// The refusal when the authorization line could not be written.
    ///
    /// I1: no side effect runs without its audit line, so the call is refused and the transaction
    /// it would have counted against records the refusal. The journal still gets the denied half.
    #[allow(clippy::too_many_arguments)]
    async fn refuse_unwritable_audit(
        &self,
        name: &str,
        action: Option<&str>,
        arrival: Arrival,
        trace: &str,
        subject: Option<Value>,
        carried: Option<&TxnId>,
        admitted: Option<&TxnId>,
    ) -> (Result<CallToolResult, CallFailure>, Option<u64>) {
        if let Some(txn) = admitted {
            self.txns.touch(txn, crate::http::now_ms());
            self.txns.record_refusal(txn);
        }
        let seq = self.publish_call_event(
            "call.denied",
            trace,
            subject,
            Self::denied_payload(name, action, arrival, "audit_unwritable", carried),
        );
        (
            Err(CallFailure::Internal(
                "the audit log is not writable; the capability was not run".to_owned(),
            )),
            seq,
        )
    }
}
