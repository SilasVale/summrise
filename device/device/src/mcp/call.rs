//! The single-call path: policy, transaction gate, audit pair, capability, answer.
//!
//! Extracted from `mcp/dispatch.rs` (the execution half of seam group G15, plus the small
//! helpers the split grew). `execute_call` stays `pub(super)` because the frame router in
//! `dispatch` calls it; every helper here is private to this module.

use rmcp::model::CallToolResult;
use serde_json::{json, Map, Value};
use summrise_core::grant::CLOCK_SKEW_MS;
use summrise_core::{
    authorize, registry, ApprovalState, ClientAttribution, Ctx, Decision, Holder, RowKind,
    SessionRef, Subject, TaskId, ToolCall, TxnId, TxnPolicy, WORKING_TXN_ARG,
};

use super::action_card::{action_title, window_of, CallCard, CardFinish};
use super::call_meta::PlanStepMeta;
use super::media;
#[cfg(test)]
use super::record_authorize_call;
use super::refusal::{RefusalCheck, RefusalKey, RefusalRecord};
use super::session::SessionHandle;
use super::task_lifecycle::{clear_current, ScopeInput, TaskCallGuard};
use super::{
    alias_target, rate_limited_data, rate_limited_message, row_kind_name, summarize_args, Arrival,
    AuditIdentity, CallContext, CallFailure, Caller, DeviceServer, RefusalFacts, ToolError,
    TxnResolution,
};
use crate::remote::CallControl;

/// The per-call fields every audit row repeats and the action card reads.
#[derive(Clone)]
pub(super) struct CallAudit<'a> {
    pub(super) id: u64,
    pub(super) name: &'a str,
    pub(super) action: Option<&'a str>,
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
    /// The server-derived action-card title (never AI prose or payload text).
    pub(super) title: &'a str,
    /// The client attribution the call carries, if any (rmcp `clientInfo`, meta client, or a
    /// stateless raw call's own stamp).
    pub(super) client: Option<&'a ClientAttribution>,
    /// The task the call is bound to (D4 C), once scope resolution named one.
    pub(super) task_id: Option<TaskId>,
    /// The resolved in-plan step index and its declared title, when one was named.
    pub(super) plan_step: Option<usize>,
    pub(super) step_title: Option<String>,
    /// The rmcp connection's own session handle on `/mcp`; `None` on raw doors.
    pub(super) session_handle: Option<SessionHandle>,
    /// The call's cancellation control: gates tell a live reconnect from a call already
    /// cancelled by its session closing.
    pub(super) control: &'a CallControl,
}

impl CallAudit<'_> {
    /// The audit identity the begin/end/deny rows carry: the O9 facts plus the additive task and
    /// client attribution decided so far.
    pub(super) fn audit_identity(&self) -> AuditIdentity<'_> {
        let mut identity = self.identity;
        identity.task_id = self.task_id.as_ref().map(TaskId::as_str);
        identity.plan_step = self.plan_step;
        identity.client_name = self.client.map(|client| client.name.as_str());
        identity.client_version = self.client.and_then(|client| client.version.as_deref());
        identity
    }
}

/// A gate's refusal answer: the tool answer and the audit sequence it was written at.
///
/// Boxed because [`CallToolResult`] is large: a gate returns this as its error variant, and an
/// unboxed pair puts that size on every success path's frame too (`clippy::result_large_err`).
pub(super) type GateAnswer = (Result<CallToolResult, CallFailure>, Option<u64>);

/// What the tool-existence and `authorize` decision says about one call, before any denial is
/// written. The auto-task path evaluates it before creating a task; `authorize_gate` applies it.
enum AuthDecision {
    Allow,
    Unknown,
    Denied(String),
    Ask,
}

/// What one pre-dispatch denial produced: an audited pair, or a `rate_limited` answer with no
/// per-call audit pair (O9 refusal storm control).
pub(super) enum Denial {
    Audited(Option<u64>),
    RateLimited(String, Value),
}

impl Denial {
    /// The refusal answer for a gate whose ordinary failure is `ordinary`.
    pub(super) fn into_answer(self, ordinary: CallFailure) -> Box<GateAnswer> {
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
    /// The one call path, with the door-parsed binding context (`_meta.summrise`, captured client
    /// attribution, rmcp session handle). Raw doors pass [`CallContext::default`].
    #[allow(clippy::too_many_lines)]
    pub(super) async fn execute_call_with_context(
        &self,
        name: &str,
        mut arguments: Map<String, Value>,
        caller: Caller<'_>,
        control: Option<CallControl>,
        context: CallContext,
    ) -> (Result<CallToolResult, CallFailure>, Option<u64>) {
        let name = self.resolve_tool_name(name);
        // **AI DOORS ONLY (C1) AND INTERNAL TOOLS NEVER (H2).** The AI doors are `/mcp`
        // (`Caller::Owner`) and the token-holding `/mcp/all` target (`Caller::Console`/`Direct`
        // with a fleet token). The local page (`Caller::Panel`) and every legacy/grant/principal
        // door keep the raw capability answers; the page's Screen/Browser/Files parsers are
        // unchanged. The internal/operator-only tools (`txn.*`, `browser.cast` and the
        // operator-only `plugins.add`/`remove`/`restart`) are refused to AI callers here — before
        // any transaction/task/audit side effect — even though no AI profile advertises them
        // (profiles filter `tools/list`, this enforces the never-callable part of the contract).
        let ai_key = self.ai_client_key(caller);
        let ai_door = ai_key.is_some();
        // The stateful `/mcp` door (`Caller::Owner`) is checked at its protocol entry
        // (`registry::call_tool`); raw `handle` calls with the install caller are the retained
        // legacy/test bridge. Every other AI door (`/mcp/all` fleet tokens) is refused here.
        if ai_door
            && !matches!(caller, Caller::Owner)
            && crate::operator::access::AI_INTERNAL_TOOLS.contains(&name)
        {
            return (
                Err(CallFailure::Arguments(format!(
                    "{name}: this internal tool is not available to AI clients; use the advertised tools and the Task API, or the operator page for internal machinery"
                ))),
                None,
            );
        }
        // `/mcp/all` answers ride one 1 MiB mesh frame; the local `/mcp` door is not bounded by
        // it. Shaping uses the transport to keep explicit pages and `next` hints reachable.
        let transport =
            if ai_door && matches!(caller, Caller::Console { .. } | Caller::Direct { .. }) {
                media::Transport::Group
            } else {
                media::Transport::Local
            };
        // A null `txn` is not a legacy transaction context: `resolve_scope` treats it as absent
        // and the schema view below ignores it. Drop it once here, before validation or
        // dispatch, so every ExemptRead capability's strict parser sees the same arguments as if
        // the caller had omitted it; otherwise a schema-tolerated null reaches the capability
        // after an auto task and its started events/audit begin already named that task.
        if arguments.get(WORKING_TXN_ARG).is_some_and(Value::is_null) {
            arguments.remove(WORKING_TXN_ARG);
        }
        let now_ms = crate::http::now_ms();
        let id = self.next_call_id();
        let arrival = caller.arrival();
        // Derived once per call, from the authenticated caller: the session it opens and any claim
        // it writes carry this door, and no later step can substitute another.
        let holder = caller.holder();
        let peer = caller.peer();
        let args_summary_owned = summarize_args(name, &arguments);
        let args_summary = args_summary_owned.as_deref();
        let action = arguments
            .get("action")
            .and_then(Value::as_str)
            .map(str::to_owned);
        let title = action_title(name, &arguments);
        // The trace the journal's pair carries: the console's own when its frame named one, so the
        // device journal and the console's audit line join on it — otherwise this device's, unique
        // per call and per process. It is minted before the first event, so a lost second half
        // still leaves a started event a reader can name.
        let trace = match caller.trace() {
            Some(trace) if !trace.is_empty() => trace.to_owned(),
            _ => format!("call-{id}"),
        };
        // One cancellation control for the whole call: a caller-provided control (mesh channel
        // close, direct target deadline), or one bounded only by the request's own lifetime. Raw
        // doors pass `None`. Every gate and the capability observe the same first reason.
        let control = control.unwrap_or_else(|| CallControl::new(u64::MAX));
        let call_deadline_ms = Some(control.deadline_ms());
        let subject = caller.subject();
        let scope_subject = subject.clone();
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
        let client = context.client.clone();
        // `task.*` tools name their task in arguments (`task_id`), not by inheritance: their audit
        // rows carry it from the request (the `task.begin` end row and every `task.end` row use
        // the answer's/registry's transaction below).
        let initial_task = if name.starts_with("task.") {
            arguments
                .get("task_id")
                .and_then(Value::as_str)
                .and_then(TaskId::parse)
        } else {
            None
        };
        // The per-call fields every audit row below repeats, gathered once.
        let mut call_audit = CallAudit {
            id,
            name,
            action: action.as_deref(),
            arrival,
            peer,
            token_id: token_id.as_deref(),
            args_summary,
            trace: &trace,
            holder: &holder,
            identity,
            started_ms: now_ms,
            title: &title,
            client: client.as_ref(),
            task_id: initial_task,
            plan_step: None,
            step_title: None,
            session_handle: context.session.clone(),
            control: &control,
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
                let facts = refusal_facts(&call_audit.audit_identity());
                return (
                    Err(CallFailure::RefusedNamed(
                        rate_limited_message(name, retry_after_ms),
                        rate_limited_data(name, retry_after_ms, &facts),
                    )),
                    None,
                );
            }
        }
        // Task control tools begin/name/end tasks through their arguments, never through the
        // call-level binding: `_meta.summrise.task`/`plan_step` on any `task.*` call (including
        // `task.begin`) is a malformed request, refused before any audit row or side effect.
        if name.starts_with("task.") {
            if context.meta.task.is_some() {
                let message = if name == "task.begin" {
                    "task.begin: _meta.summrise.task is not allowed; task.begin begins a new task, \
                     and later calls bind that task with the task_id it answers or the \
                     connection's current task"
                        .to_owned()
                } else {
                    format!(
                        "{name}: _meta.summrise.task is not allowed on task tools; task.* names \
                         its task with the task_id argument"
                    )
                };
                return (Err(CallFailure::Arguments(message)), None);
            }
            if context.meta.plan_step != PlanStepMeta::Absent {
                return (
                    Err(CallFailure::Arguments(format!(
                        "{name}: _meta.summrise.plan_step is not allowed on task tools; plan \
                         steps belong to work calls bound to a task"
                    ))),
                    None,
                );
            }
        }
        let window = window_of(name, &arguments, named_session.as_deref());
        let current = match &context.session {
            Some(handle) => handle
                .lock()
                .unwrap_or_else(|poison| poison.into_inner())
                .current_task
                .clone(),
            None => self.txns.holder_current(&holder),
        };
        let scope_input = ScopeInput {
            name,
            arguments: &arguments,
            holder: &holder,
            control: &control,
            meta: &context.meta,
            current,
            client: client.as_ref(),
            trace: &trace,
            subject: scope_subject.as_ref(),
            session_handle: context.session.as_ref(),
        };
        // **RESOLUTION COMES BEFORE `authorize`.** The explicit task, the inherited task (named
        // session / current), the legacy transaction and the auto-task decision are all resolved
        // first, so every refusal below carries the same task/transaction on its audit row and
        // action card.
        let mut resolution = match self.resolve_scope(&scope_input).await {
            Ok(resolution) => resolution,
            Err(refusal) => {
                call_audit.task_id = refusal.task_id;
                call_audit.plan_step = refusal.plan_step;
                call_audit.step_title = None;
                self.record_card_start(&call_audit, args_summary, window.clone(), now_ms);
                let _started = self.publish_call_event(
                    "call.started",
                    &trace,
                    subject.clone(),
                    Self::started_payload(&call_audit, refusal.carried.as_ref()),
                );
                let denial = self
                    .deny(
                        &call_audit,
                        "deny",
                        refusal.kind,
                        refusal.counted.as_ref(),
                        refusal.carried.as_ref(),
                        subject,
                    )
                    .await;
                let failure = match refusal.data {
                    Some(data) => CallFailure::RefusedNamed(refusal.message, data),
                    None => CallFailure::Refused(refusal.message),
                };
                return *denial.into_answer(failure);
            }
        };
        let auto_task = resolution.auto_task;
        call_audit.task_id = resolution.task.as_ref().map(|task| task.id.clone());
        call_audit.plan_step = resolution.plan_step;
        call_audit.step_title = resolution.step_title.clone();
        // A task-bound call holds its task's in-flight mark for the whole dispatch: capacity
        // eviction skips a task with a call running, and `Drop` clears the mark on every exit.
        // An auto task does not exist yet; its guard is taken once it is created below.
        let mut task_guard = if auto_task {
            None
        } else {
            resolution
                .task
                .as_ref()
                .map(|task| TaskCallGuard::new(&self.txns, &task.txn))
        };
        self.record_card_start(&call_audit, args_summary, window.clone(), now_ms);
        // D9/D10: every dispatched call is registered in the in-flight table with its control, so
        // operator cancel, a take-over drain and a connection close can cancel it (and wait for
        // its audit end). The guard removes the entry and signals drain waiters on drop.
        let mut in_flight_sessions: Vec<String> = Vec::new();
        if let Some(session) = resolution.session.as_ref() {
            in_flight_sessions.push(session.as_str().to_owned());
        }
        if let Some(session) = named_session.as_ref() {
            if !in_flight_sessions.contains(session) {
                in_flight_sessions.push(session.clone());
            }
        }
        let _call_guard = self.operator.calls.register(
            &trace,
            name,
            resolution.task.as_ref().map(|task| task.id.as_str()),
            in_flight_sessions,
            holder.kind.as_str(),
            &control,
            now_ms,
        );

        // F1 + §4.2: a bare AI call's auto task is created only after the tool exists, the caller
        // is authorized for it, its arguments pass the declared schema, and the audit log is
        // writable. For a bare call `task.started` and `call.started` are therefore published
        // together after the audit begin line is on disk and before dispatch; a refused or
        // malformed call creates no task and publishes no `task.*` event, while `call.started`
        // still precedes every side effect and the `call.started`/`call.finished` pair stays
        // adjacent for the page and the journal.
        let mut auto_created: Option<TaskId> = None;
        let mut auto_call_started = false;
        let authorize_ask;
        let mut approval_handled = false;
        let subject = if auto_task {
            let decision = self.evaluate_authorization(caller, name, now_ms);
            authorize_ask = matches!(decision, AuthDecision::Ask);
            if !matches!(decision, AuthDecision::Allow | AuthDecision::Ask) {
                let _started = self.publish_call_event(
                    "call.started",
                    &trace,
                    subject.clone(),
                    Self::started_payload(&call_audit, None),
                );
                return *self
                    .deny_authorization(&call_audit, caller, &resolution, decision, subject)
                    .await;
            }
            // 2. Pause gate: a bare AI call has no task yet, so only the device-wide pause can
            //    refuse it here (task pause/handover is decided in scope resolution).
            let subject = if self.operator.control.is_operator_paused() {
                let _started = self.publish_call_event(
                    "call.started",
                    &trace,
                    subject.clone(),
                    Self::started_payload(&call_audit, None),
                );
                auto_call_started = true;
                match self.pause_gate(&call_audit, &resolution, subject).await {
                    Ok(subject) => subject,
                    Err(answer) => return *answer,
                }
            } else {
                subject
            };
            // 3. Schema validation before any approval or task.
            if let Err(message) = validate_tool_arguments(name, &arguments, &self.plugins) {
                if !auto_call_started {
                    let _started = self.publish_call_event(
                        "call.started",
                        &trace,
                        subject.clone(),
                        Self::started_payload(&call_audit, None),
                    );
                }
                let denial = self
                    .deny(&call_audit, "deny", "arguments", None, None, subject)
                    .await;
                return *denial.into_answer(CallFailure::Arguments(message));
            }
            // 3b. Semantic argument validation before any approval or task: a targeted list of
            //     rules the JSON schema cannot express (terminal kind/field combinations and goal
            //     sentences, journal.day range order/span, browser.type's byte cap). This is not
            //     every built-in argument rule; the capability fallback below still has to drop
            //     an auto task for a future/unmirrored `Arguments`. For the rules listed here a
            //     schema-valid but semantically malformed call creates no task, no
            //     `task.started`, no attached session and no audit row naming a task; the
            //     capability never runs.
            if let Err(failure) = validate_semantic_arguments(name, &arguments) {
                if !auto_call_started {
                    let _started = self.publish_call_event(
                        "call.started",
                        &trace,
                        subject.clone(),
                        Self::started_payload(&call_audit, None),
                    );
                }
                let (decision, kind, ordinary) = match failure {
                    SemanticFailure::Arguments(message) => {
                        ("deny", "arguments", CallFailure::Arguments(message))
                    }
                    SemanticFailure::Refused(message) => {
                        ("allow", "refused", CallFailure::Refused(message))
                    }
                };
                let denial = self
                    .deny(&call_audit, decision, kind, None, None, subject)
                    .await;
                return *denial.into_answer(ordinary);
            }
            // 4. Audit preflight: no approval prompt or task when the log cannot record one.
            if !self.audit.can_append().await {
                if !auto_call_started {
                    let _started = self.publish_call_event(
                        "call.started",
                        &trace,
                        subject.clone(),
                        Self::started_payload(&call_audit, None),
                    );
                }
                return self
                    .refuse_unwritable_audit(&call_audit, None, subject, None)
                    .await;
            }
            // 5. Approval policy: an Ask from authorization or the device-local `ask_tools` waits
            //    for one local-page decision (or refuses) before the auto task exists.
            let needs_approval = self.approval_needed(&call_audit, caller, authorize_ask);
            let subject = if needs_approval {
                if !auto_call_started {
                    let _started = self.publish_call_event(
                        "call.started",
                        &trace,
                        subject.clone(),
                        Self::started_payload(&call_audit, None),
                    );
                    auto_call_started = true;
                }
                match self
                    .policy_gate(
                        &call_audit,
                        caller,
                        &resolution,
                        &arguments,
                        subject,
                        &control,
                        call_deadline_ms,
                        authorize_ask,
                    )
                    .await
                {
                    Ok(subject) => subject,
                    Err(answer) => return *answer,
                }
            } else {
                subject
            };
            approval_handled = true;
            let created = match self
                .begin_auto_task(&scope_input, now_ms, resolution.supersede_auto.as_ref())
                .await
            {
                Ok(task) => task,
                Err(refusal) => {
                    if !auto_call_started {
                        let _started = self.publish_call_event(
                            "call.started",
                            &trace,
                            subject.clone(),
                            Self::started_payload(&call_audit, None),
                        );
                    }
                    let denial = self
                        .deny(
                            &call_audit,
                            "deny",
                            refusal.kind,
                            refusal.counted.as_ref(),
                            refusal.carried.as_ref(),
                            subject,
                        )
                        .await;
                    let failure = match refusal.data {
                        Some(data) => CallFailure::RefusedNamed(refusal.message, data),
                        None => CallFailure::Refused(refusal.message),
                    };
                    return *denial.into_answer(failure);
                }
            };
            let task = self.adopt_auto_task(&scope_input, created);
            auto_created = Some(task.id.clone());
            // The action card started before the task existed; bind it now so the running call
            // (and every failure branch that keeps the task) appears under the task's calls.
            self.calls.bind_task(&trace, &task.id);
            self.operator.calls.set_task(&trace, task.id.as_str());
            task_guard = Some(TaskCallGuard::new(&self.txns, &task.txn));
            resolution.task = Some(task.clone());
            resolution.auto_task = false;
            resolution.supersede_auto = None;
            resolution.candidate = Some(task.txn.clone());
            resolution.counted = Some(task.txn.clone());
            resolution.carried = Some(task.txn.clone());
            call_audit.task_id = Some(task.id.clone());
            call_audit.plan_step = None;
            call_audit.step_title = None;
            subject
        } else {
            // §4.2: the started half is written before anything can have a side effect. A crash
            // between the halves leaves a started event with no outcome, which is the honest
            // record of a call whose answer was never written.
            let _started = self.publish_call_event(
                "call.started",
                &trace,
                subject.clone(),
                Self::started_payload(&call_audit, resolution.carried.as_ref()),
            );
            // Pause gate (page/operator calls exempt): device-wide `operator_paused`; a task-level
            // pause/handover refusal was already decided in scope resolution.
            let subject = match self.pause_gate(&call_audit, &resolution, subject).await {
                Ok(subject) => subject,
                Err(answer) => return *answer,
            };
            // Authorization: Deny refuses; Ask proceeds to the approval policy gate below.
            match self
                .authorize_gate(&call_audit, caller, &resolution, now_ms, subject)
                .await
            {
                Ok((subject, ask)) => {
                    authorize_ask = ask;
                    subject
                }
                Err(answer) => return *answer,
            }
        };

        // The policy gate: a Required tool needs a working task/transaction of the right scope; a
        // task-bound exempt read is admitted through its own task transaction so it counts.
        let (admitted, subject) = match self
            .admit_gate(&call_audit, &resolution, &holder, subject)
            .await
        {
            Ok(gated) => gated,
            Err(answer) => return *answer,
        };
        // Required calls carry the gate's argument for the gate; exempt journal reads also strip
        // an old console's stray tag. `txn.commit`/`txn.abort` are neither, so their own record
        // argument reaches the capability. A null `txn` was already dropped at call entry.
        if resolution.policy == TxnPolicy::Required
            || matches!(name, "journal.get" | "journal.read" | "journal.day")
        {
            arguments.remove(WORKING_TXN_ARG);
        }
        // Approval policy gate (§6): after admission and the internal txn argument is stripped,
        // the exact effective arguments are fixed. A call whose authorization did not refuse it
        // either passes or waits for one local-page decision. Page/operator calls are exempt; an
        // auto-task call already ran this gate above (before its task existed).
        let subject = if approval_handled {
            subject
        } else {
            match self
                .policy_gate(
                    &call_audit,
                    caller,
                    &resolution,
                    &arguments,
                    subject,
                    &control,
                    call_deadline_ms,
                    authorize_ask,
                )
                .await
            {
                Ok(subject) => subject,
                Err(answer) => return *answer,
            }
        };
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
            .audit_gate(&call_audit, now_ms, &resolution, &admitted, subject)
            .await
        {
            Ok(subject) => subject,
            Err(subject) => {
                if let Some(task_id) = auto_created.as_ref() {
                    self.txns.discard_auto_task(task_id);
                    clear_current(
                        call_audit.session_handle.as_ref(),
                        &holder,
                        task_id,
                        &self.txns,
                    );
                    self.calls.clear_task(&trace);
                    call_audit.task_id = None;
                    call_audit.plan_step = None;
                    call_audit.step_title = None;
                }
                let answer = self
                    .refuse_unwritable_audit(
                        &call_audit,
                        resolution.carried.as_ref(),
                        subject,
                        admitted.as_ref(),
                    )
                    .await;
                return *Box::new(answer);
            }
        };

        if auto_created.is_some() {
            if let Some(task) = resolution.task.as_ref() {
                // `task.started` precedes the call pair: the task exists, its audit begin line is
                // durable, and the call is about to run under it.
                let payload = task.event_facts(Some(&trace));
                let _ = super::publish_task_event(
                    self.bus.as_deref(),
                    "task.started",
                    scope_subject.as_ref(),
                    Some(&trace),
                    payload,
                );
            }
            // An approval-waiting bare call published `call.started` before its approval rows;
            // every other bare call publishes it here, right after `task.started` and the audit
            // begin line (F1: the started half stays the newest row before dispatch).
            if !auto_call_started {
                let _started = self.publish_call_event(
                    "call.started",
                    &trace,
                    subject.clone(),
                    Self::started_payload(&call_audit, resolution.carried.as_ref()),
                );
            }
        }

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
        let browser_close_target: Option<String> = if name == "browser.close" {
            arguments
                .get("target")
                .and_then(Value::as_str)
                .map(str::to_owned)
        } else {
            None
        };
        // Drop-guard before dispatch (D9): a caller that disconnected, cancelled or hit its
        // deadline after the gates gets a structured cancelled refusal and the capability is
        // never invoked. A pre-dispatch cancellation rolls back a just-created auto task.
        let result = if let Some(reason) = control.reason() {
            if let Some(auto_id) = auto_created.take() {
                self.txns.discard_auto_task(&auto_id);
                clear_current(
                    call_audit.session_handle.as_ref(),
                    &holder,
                    &auto_id,
                    &self.txns,
                );
                self.calls.clear_task(&trace);
                call_audit.task_id = None;
                call_audit.plan_step = None;
                call_audit.step_title = None;
            }
            let kind = if matches!(reason, crate::remote::CancelReason::Deadline) {
                "timeout"
            } else {
                "cancelled"
            };
            Err(ToolError::Declined {
                kind,
                message: format!(
                    "{name}: the call was cancelled before dispatch; nothing ran ({})",
                    reason.cause()
                ),
                data: Some(json!({
                    "code": reason.code(),
                    "cause": reason.cause(),
                    "cancelled": true,
                    "may_have_run": false,
                    "state": "cancelled",
                    "tool": name,
                    "call": trace,
                })),
            })
        } else {
            self.invoke(
                name,
                arguments,
                ai_door,
                transport,
                &holder,
                session.clone(),
                work_session,
                resolution.task.as_ref().map(|task| &task.id),
                client.as_ref(),
                &trace,
                subject.as_ref(),
                Some(&control),
            )
            .await
        };
        if let Some(task_id) = auto_created.as_ref() {
            // Defensive fallback for a capability rule preflight does not mirror (schema and
            // semantic preflight cover only the listed built-in rules, not every argument rule
            // a capability may apply). If a future or unmirrored rule still answers `Arguments`
            // after dispatch, drop the auto task and detach its sessions so no ghost survives.
            // The `task.started`/`call.started` events and audit begin already published for
            // this task are not rewritten; only the listed preflight rules avoid that window.
            let rollback = matches!(&result, Err(ToolError::Arguments(_)));
            if rollback {
                self.txns.discard_auto_task(task_id);
                clear_current(
                    call_audit.session_handle.as_ref(),
                    &holder,
                    task_id,
                    &self.txns,
                );
                self.calls.clear_task(&trace);
                call_audit.task_id = None;
                call_audit.plan_step = None;
                call_audit.step_title = None;
            }
        }
        // A browser page the AI closes stops being an open session of its task; the task keeps
        // the closed record and the journal gets the matching `task.session` closed row.
        if result.is_ok() {
            if let (Some(target), Some(task)) =
                (browser_close_target.as_deref(), resolution.task.as_ref())
            {
                let session_id = format!("browser:{target}");
                if let Some((closed_task, opened)) = self
                    .txns
                    .close_task_session(&SessionRef::new(session_id.as_str()))
                {
                    let _ = super::publish_task_event(
                        self.bus.as_deref(),
                        "task.session",
                        subject.as_ref(),
                        Some(&trace),
                        json!({
                            "task_id": closed_task.as_str(),
                            "state": "closed",
                            "session_id": session_id,
                            "kind": "browser",
                            "tool": "browser.close",
                            "started_at_ms": opened.started_at_ms,
                            "call": trace,
                        }),
                    );
                }
                let _ = task;
            }
        }
        let _ = task_guard;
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

    /// Admit the resolved transaction candidate, or refuse the call when it is not a working
    /// transaction of the right scope: the denial pair is written here, and the refusal is the answer.
    async fn admit_gate(
        &self,
        audit: &CallAudit<'_>,
        resolution: &TxnResolution,
        holder: &Holder,
        subject: Option<Value>,
    ) -> Result<(Option<TxnId>, Option<Value>), Box<GateAnswer>> {
        let name = audit.name;
        // A task-bound call is admitted through its task's own transaction (D7: its calls count
        // against the task), including an ExemptRead call that names a task.
        let admitted = if resolution.task.is_some() {
            resolution.carried.clone()
        } else {
            match self.admit_txn(name, resolution, holder) {
                Ok(admitted) => admitted,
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
                    return Err(denial.into_answer(CallFailure::Refused(message)));
                }
            }
        };
        Ok((admitted, subject))
    }

    /// Decide whether the call may run without writing anything: resolve the tool's destructive
    /// flag/plugin existence, run `authorize`, and answer Allow / Unknown / Denied / Ask. The
    /// auto-task path calls this before creating any task; every other call goes through
    /// `authorize_gate`, which uses the same decision.
    fn evaluate_authorization(&self, caller: Caller<'_>, name: &str, now_ms: i64) -> AuthDecision {
        let destructive = match registry::is_destructive(name) {
            Some(destructive) => destructive,
            None => match self.plugin_tool_destructive(name) {
                Some(destructive) => destructive,
                None => return AuthDecision::Unknown,
            },
        };
        let policy = Self::caller_grant(caller);
        let context = Self::caller_context(caller, &policy, caller.arrival(), now_ms);
        let call = ToolCall::new(name.to_owned(), destructive);
        #[cfg(test)]
        record_authorize_call();
        match authorize(&context, &call) {
            Decision::Allow => AuthDecision::Allow,
            Decision::Deny { reason } => AuthDecision::Denied(reason.to_string()),
            Decision::Ask { .. } => AuthDecision::Ask,
        }
    }

    /// Write the denial pair an `evaluate_authorization` decision calls for. Only called for a
    /// non-Allow decision; answers the refusal the call returns.
    async fn deny_authorization(
        &self,
        audit: &CallAudit<'_>,
        _caller: Caller<'_>,
        resolution: &TxnResolution,
        decision: AuthDecision,
        subject: Option<Value>,
    ) -> Box<GateAnswer> {
        match decision {
            AuthDecision::Allow => unreachable!("a denial is only built for a non-Allow decision"),
            AuthDecision::Unknown => {
                let message = format!("unknown tool: {}", audit.name);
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
                denial.into_answer(CallFailure::Arguments(message))
            }
            AuthDecision::Denied(detail) => {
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
                denial.into_answer(CallFailure::Denied(detail))
            }
            // `Ask` never reaches this denial builder: it is forwarded to the approval policy
            // gate (`policy_gate`), which creates a pending approval or answers
            // `approval_unavailable` / `approval_denied` / ... — never the legacy `-32002`.
            AuthDecision::Ask => unreachable!("Ask is decided by the approval gate"),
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
    ) -> Result<(Option<Value>, bool), Box<GateAnswer>> {
        let decision = self.evaluate_authorization(caller, audit.name, now_ms);
        match decision {
            AuthDecision::Allow => Ok((subject, false)),
            // Authorization asks a human; whether that ask waits for the local page (or is
            // answered by standing consent) is the approval policy gate's decision, made after
            // admission with the exact effective arguments.
            AuthDecision::Ask => Ok((subject, true)),
            AuthDecision::Unknown | AuthDecision::Denied(_) => Err(self
                .deny_authorization(audit, caller, resolution, decision, subject)
                .await),
        }
    }

    /// Write the authorization line before the capability runs. The admitted transaction is
    /// touched only after the line is on disk. Threads the subject back on success, or returns it
    /// with `Err` when the begin line could not be written so the caller can roll back a just-
    /// created auto task (and clear its audit/card attribution) before answering the refusal.
    async fn audit_gate(
        &self,
        audit: &CallAudit<'_>,
        now_ms: i64,
        resolution: &TxnResolution,
        admitted: &Option<TxnId>,
        subject: Option<Value>,
    ) -> Result<Option<Value>, Option<Value>> {
        // The trace join key is on both halves; when the call names no session but rides a
        // session-bound transaction, the end row and begin row both carry the transaction's
        // session so an operator can join the call to the session it worked on.
        let carried_session: Option<String> = resolution
            .carried
            .as_ref()
            .and_then(|txn| self.txns.get(txn))
            .and_then(|txn| txn.session().map(|session| session.as_str().to_owned()));
        let mut begin_identity = audit.audit_identity();
        if begin_identity.session.is_none() {
            begin_identity.session = carried_session
                .as_deref()
                .or_else(|| resolution.session.as_ref().map(SessionRef::as_str));
        }
        if !self
            .audit_begin_enriched(
                audit.id,
                now_ms,
                audit.name,
                "allow",
                audit.arrival,
                audit.peer,
                audit.token_id,
                audit.args_summary,
                resolution.carried.as_ref(),
                Some(audit.trace),
                resolution.policy == TxnPolicy::Bootstrap,
                &begin_identity,
            )
            .await
        {
            return Err(subject);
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
    pub(crate) fn resolve_tool_name<'a>(&self, name: &'a str) -> &'a str {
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
            Caller::Owner | Caller::Panel => None,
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
            Caller::Owner | Caller::Panel => Ctx {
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

    /// Add the call's task, plan-step, client and session attribution to a journal payload.
    ///
    /// D11: `txn` is internal legacy machinery and never appears in page/AI-facing events; the
    /// audit rows keep the transaction join key. `_txn` is accepted so callers keep passing the
    /// same facts to audit and event paths from one place.
    pub(super) fn add_attribution(
        payload: &mut Value,
        audit: &CallAudit<'_>,
        _txn: Option<&TxnId>,
    ) {
        if let Some(task_id) = &audit.task_id {
            payload["task_id"] = json!(task_id.as_str());
        }
        if let Some(step) = audit.plan_step {
            payload["plan_step"] = json!(step);
        }
        if let Some(title) = &audit.step_title {
            payload["step_title"] = json!(title);
        }
        if let Some(client) = audit.client {
            payload["client_name"] = json!(client.name);
            if let Some(version) = &client.version {
                payload["client_version"] = json!(version);
            }
        }
        if let Some(session) = audit.identity.session {
            payload["session_id"] = json!(session);
        }
    }

    /// The `call.started` row: the tool, door, derived title and the binding already resolved
    /// (task, plan step, client, session, txn), with `state: "running"`.
    pub(super) fn started_payload(audit: &CallAudit<'_>, txn: Option<&TxnId>) -> Value {
        let mut payload = json!({
            "tool": audit.name,
            "door": audit.arrival.as_str(),
            "state": "running",
            "title": audit.title,
            "row_kind": row_kind_name(RowKind::of_row(audit.name, audit.action, "call.started")),
        });
        Self::add_attribution(&mut payload, audit, txn);
        payload
    }

    /// The journal row a denied call publishes: closed-set facts, never an argument value.
    pub(super) fn denied_payload(audit: &CallAudit<'_>, kind: &str, txn: Option<&TxnId>) -> Value {
        let mut payload = json!({
            "tool": audit.name,
            "door": audit.arrival.as_str(),
            "ok": false,
            "state": "denied",
            "reason": kind,
            "title": audit.title,
            "row_kind": row_kind_name(RowKind::of_row(audit.name, audit.action, "call.denied")),
        });
        Self::add_attribution(&mut payload, audit, txn);
        payload
    }

    /// Record the started action card for one call (the ring the page reads).
    fn record_card_start(
        &self,
        audit: &CallAudit<'_>,
        args_summary: Option<&str>,
        window: Option<String>,
        now_ms: i64,
    ) {
        self.calls.begin(CallCard {
            trace: audit.trace.to_owned(),
            tool: audit.name.to_owned(),
            title: audit.title.to_owned(),
            args_summary: args_summary.map(str::to_owned),
            task_id: audit.task_id.clone(),
            plan_step: audit.plan_step,
            step_title: audit.step_title.clone(),
            session_id: audit.identity.session.map(str::to_owned),
            window,
            state: "running",
            started_at_ms: now_ms,
            ms: None,
            ok: None,
            error_kind: None,
            client_name: audit.client.map(|client| client.name.clone()),
            client_version: audit.client.and_then(|client| client.version.clone()),
        });
    }

    /// Complete one call's action card with what the ending knew.
    pub(super) fn finish_card(
        &self,
        audit: &CallAudit<'_>,
        state: &'static str,
        ok: bool,
        error_kind: Option<&str>,
        ms: u64,
        extra: CardFinish,
    ) {
        let mut finish = extra;
        finish.state = Some(state);
        finish.ok = Some(ok);
        if finish.ms.is_none() {
            finish.ms = Some(ms);
        }
        if finish.error_kind.is_none() {
            finish.error_kind = error_kind.map(str::to_owned);
        }
        self.calls.finish(audit.trace, finish);
    }

    /// Write the refusal pair for a call that never reached its capability.
    pub(super) async fn deny(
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
        let identity = audit.audit_identity();
        let facts = refusal_facts(&identity);
        let now_ms = crate::http::now_ms();
        let ms = now_ms.saturating_sub(audit.started_ms).max(0) as u64;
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
                        &identity,
                        audit.started_ms,
                        Self::denied_payload(audit, kind, carried),
                    )
                    .await;
                self.finish_card(
                    audit,
                    "denied",
                    false,
                    Some(kind),
                    ms,
                    CardFinish::default(),
                );
                Denial::Audited(seq)
            }
            RefusalRecord::RateLimited {
                retry_after_ms,
                aggregates,
            } => {
                self.audit_refusal_aggregates(audit.name, aggregates).await;
                self.finish_card(
                    audit,
                    "denied",
                    false,
                    Some("rate_limited"),
                    ms,
                    CardFinish::default(),
                );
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
    async fn refuse_unwritable_audit(
        &self,
        audit: &CallAudit<'_>,
        carried: Option<&TxnId>,
        subject: Option<Value>,
        admitted: Option<&TxnId>,
    ) -> GateAnswer {
        if let Some(txn) = admitted {
            self.txns.touch(txn, crate::http::now_ms());
            self.txns.record_refusal(txn);
        }
        let now_ms = crate::http::now_ms();
        let ms = now_ms.saturating_sub(audit.started_ms).max(0) as u64;
        self.finish_card(
            audit,
            "failed",
            false,
            Some("audit_unwritable"),
            ms,
            CardFinish::default(),
        );
        let seq = self.publish_call_event(
            "call.denied",
            audit.trace,
            subject,
            Self::denied_payload(audit, "audit_unwritable", carried),
        );
        (
            Err(CallFailure::Internal(
                "the audit log is not writable; the capability was not run".to_owned(),
            )),
            seq,
        )
    }
}

/// A bounded, printable rendering of an argument field name for a `-32602` sentence; the value
/// is never echoed and the name is capped so a malformed argument cannot smuggle a payload.
fn bounded_arg_field(name: &str) -> String {
    let mut shown = String::new();
    for character in name.chars() {
        if shown.len() >= 40 {
            shown.push_str("...");
            break;
        }
        if character.is_ascii_alphanumeric() || matches!(character, '_' | '-' | '.') {
            shown.push(character);
        } else {
            shown.push('?');
        }
    }
    if shown.is_empty() {
        "<empty>".to_owned()
    } else {
        shown
    }
}

/// Render a numeric schema bound without a trailing `.0` for integral bounds.
fn display_bound(bound: f64) -> String {
    if bound.fract() == 0.0 && bound.abs() < 9.0e15 {
        format!("{}", bound as i64)
    } else {
        format!("{bound}")
    }
}

/// Validate a bare AI call's arguments against its declared tool schema before an auto task is
/// created. The schema is the same one `tools/list` advertises (a built-in registry tool's, or a
/// running plugin's advertised `inputSchema`), so a missing/mistyped/unknown argument is refused
/// `-32602` without creating a task. A plugin can still apply rules beyond its advertised schema
/// (unclassifiable here); those surface as a normal plugin refusal on dispatch.
fn validate_tool_arguments(
    name: &str,
    arguments: &Map<String, Value>,
    plugins: &crate::plugins::host::PluginHost,
) -> Result<(), String> {
    let schema = if let Some(definition) = registry::tool(name) {
        super::registry::input_schema(definition)
    } else {
        match plugins.tools().into_iter().find(|tool| tool.name == name) {
            Some(view) => view.input_schema,
            None => return Ok(()),
        }
    };
    // The auto path only runs when no legacy transaction was named. A null `txn` was dropped at
    // call entry and the gate reads any explicit one before capabilities, so the schema view
    // never includes `txn` and omitting it is not a schema error.
    let mut cleaned = arguments.clone();
    cleaned.remove(WORKING_TXN_ARG);
    // `terminal.create.kind` has a capability-typed refusal for an unknown string (the tool-level
    // "not supported" answer, not a `-32602`); let the semantic preflight decide that case while
    // the rest of the schema still validates. Every other `kind` enum (monitor, forward, auth,
    // plugin schemas) stays an ordinary `-32602`.
    if name == "terminal.create"
        && cleaned
            .get("kind")
            .and_then(Value::as_str)
            .is_some_and(|kind| !matches!(kind, "pty" | "ssh" | "serial"))
    {
        cleaned.insert("kind".to_owned(), Value::String("pty".to_owned()));
    }
    let mut errors = Vec::new();
    check_schema(&schema, &Value::Object(cleaned), "arguments", &mut errors);
    if errors.is_empty() {
        return Ok(());
    }
    let message = errors.join("; ");
    // `journal.day`'s two bounds are the whole argument contract; its own refusal explains the
    // semantic role of a missing bound (the schema supplies the field check, this keeps the
    // capability's diagnostic sentence).
    if name == "journal.day" {
        if message.contains("missing field `day_start_ms`") {
            return Err(format!(
                "{name}: `day_start_ms` is the first moment of the range and is required"
            ));
        }
        if message.contains("missing field `day_end_ms`") {
            return Err(format!(
                "{name}: `day_end_ms` is the moment after the range and is required"
            ));
        }
    }
    Err(format!("{name}: {message}"))
}

/// A semantic argument failure the capability would otherwise have answered after dispatch.
#[derive(Debug)]
enum SemanticFailure {
    /// Malformed arguments: `-32602`, exactly as a schema-invalid call.
    Arguments(String),
    /// A capacity-typed tool refusal whose rule is an argument value (e.g. an unsupported
    /// terminal kind): the legacy tool-level error result, not a protocol error.
    Refused(String),
}

/// Validate the targeted capability argument rules that JSON Schema cannot express, before an
/// auto task exists. These are the same rules the capability applies at dispatch for the tools
/// listed below (the terminal rules share their helper; journal.day and browser.type mirror
/// their parse/byte checks); this is not every built-in argument rule, so the defensive
/// post-dispatch rollback remains for an unmirrored `Arguments`. A bare call that fails one of
/// the rules listed here leaves no task, no task event, no attached session and no audit row
/// naming a task.
fn validate_semantic_arguments(
    name: &str,
    arguments: &Map<String, Value>,
) -> Result<(), SemanticFailure> {
    match name {
        "terminal.create" | "terminal.goal" => {
            match crate::capabilities::terminal::validate_arguments(name, arguments) {
                Ok(()) => Ok(()),
                Err(ToolError::Arguments(message)) => Err(SemanticFailure::Arguments(message)),
                Err(ToolError::Refused(message)) => Err(SemanticFailure::Refused(message)),
                // Only `Arguments` and `Refused` can come from argument validation; anything
                // else would be a capability bug and is left to the capability itself.
                Err(_) => Ok(()),
            }
        }
        "journal.day" => {
            let start = arguments.get("day_start_ms").and_then(Value::as_u64);
            let end = arguments.get("day_end_ms").and_then(Value::as_u64);
            if let (Some(start), Some(end)) = (start, end) {
                if end <= start {
                    return Err(SemanticFailure::Arguments(format!(
                        "{name}: `day_end_ms` must be after `day_start_ms`: the range is half-open, \
                         [start, end)"
                    )));
                }
                if end - start > 26 * 60 * 60 * 1000 {
                    return Err(SemanticFailure::Arguments(format!(
                        "{name}: the range must be no more than 26 hours apart"
                    )));
                }
            }
            Ok(())
        }
        "browser.type" => {
            if let Some(text) = arguments.get("text").and_then(Value::as_str) {
                let cap = crate::capabilities::browser::TEXT_MAX_BYTES;
                if text.len() > cap {
                    return Err(SemanticFailure::Arguments(format!(
                        "{name}: text_too_long: the text is {} bytes; the cap is {cap} bytes",
                        text.len()
                    )));
                }
            }
            Ok(())
        }
        _ => Ok(()),
    }
}

fn check_schema(schema: &Value, value: &Value, path: &str, errors: &mut Vec<String>) {
    let Some(object) = schema.as_object() else {
        return;
    };
    if let Some(one_of) = object.get("oneOf").and_then(Value::as_array) {
        let matches = one_of
            .iter()
            .any(|candidate| check_schema_silent(candidate, value));
        if !matches {
            errors.push(format!("{path} does not match any allowed shape"));
            return;
        }
    }
    if let Some(expected) = object.get("type").and_then(Value::as_str) {
        let type_ok = match expected {
            "object" => value.is_object(),
            "array" => value.is_array(),
            "string" => value.is_string(),
            "integer" => value.is_i64() || value.is_u64(),
            "number" => value.is_number(),
            "boolean" => value.is_boolean(),
            "null" => value.is_null(),
            _ => true,
        };
        if !type_ok {
            errors.push(format!("{path} must be a {expected}"));
            return;
        }
    }
    if let Some(enum_values) = object.get("enum").and_then(Value::as_array) {
        if !enum_values.iter().any(|allowed| allowed == value) {
            errors.push(format!("{path} is not one of the allowed values"));
            return;
        }
    }
    if let Some(text) = value.as_str() {
        let length = text.chars().count();
        if let Some(min) = object.get("minLength").and_then(Value::as_u64) {
            if (length as u64) < min {
                errors.push(format!("{path} must be at least {min} character(s)"));
            }
        }
        if let Some(max) = object.get("maxLength").and_then(Value::as_u64) {
            if (length as u64) > max {
                errors.push(format!("{path} must be at most {max} character(s)"));
            }
        }
    }
    if let Some(number) = value.as_f64() {
        let min = object.get("minimum").and_then(Value::as_f64);
        let max = object.get("maximum").and_then(Value::as_f64);
        match (min, max) {
            (Some(min), Some(max)) if number < min || number > max => {
                errors.push(format!(
                    "{path} must be between {} and {}",
                    display_bound(min),
                    display_bound(max)
                ));
            }
            (Some(min), _) if number < min => {
                errors.push(format!("{path} must be at least {}", display_bound(min)));
            }
            (_, Some(max)) if number > max => {
                errors.push(format!("{path} must be at most {}", display_bound(max)));
            }
            _ => {}
        }
    }
    if let Some(items) = value.as_array() {
        if let Some(min) = object.get("minItems").and_then(Value::as_u64) {
            if (items.len() as u64) < min {
                errors.push(format!("{path} must have at least {min} item(s)"));
            }
        }
        if let Some(max) = object.get("maxItems").and_then(Value::as_u64) {
            if (items.len() as u64) > max {
                errors.push(format!("{path} must have at most {max} item(s)"));
            }
        }
        if let Some(item_schema) = object.get("items") {
            for (index, item) in items.iter().enumerate() {
                check_schema(item_schema, item, &format!("{path}[{index}]"), errors);
            }
        }
    }
    if let Some(map) = value.as_object() {
        if let Some(required) = object.get("required").and_then(Value::as_array) {
            for name in required.iter().filter_map(Value::as_str) {
                if !map.contains_key(name) {
                    errors.push(format!("missing field `{}`", bounded_arg_field(name)));
                }
            }
        }
        let properties = object.get("properties").and_then(Value::as_object);
        for (key, item) in map {
            let child_path = if path == "arguments" {
                bounded_arg_field(key)
            } else {
                format!("{path}.{}", bounded_arg_field(key))
            };
            match properties.and_then(|properties| properties.get(key)) {
                Some(child_schema) => check_schema(child_schema, item, &child_path, errors),
                None => match object.get("additionalProperties") {
                    Some(Value::Bool(false)) => {
                        // Never echo the unknown field name (it is caller bytes): name the
                        // declared arguments instead, as the capability's own refusal does.
                        let required_order = object
                            .get("required")
                            .and_then(Value::as_array)
                            .map(|names| {
                                names
                                    .iter()
                                    .filter_map(Value::as_str)
                                    .map(str::to_owned)
                                    .collect::<Vec<_>>()
                            })
                            .unwrap_or_default();
                        let mut accepted_names = required_order;
                        if let Some(properties) = properties {
                            let mut rest: Vec<String> = properties
                                .keys()
                                .filter(|name| !accepted_names.iter().any(|known| known == *name))
                                .cloned()
                                .collect();
                            rest.sort();
                            accepted_names.extend(rest);
                        }
                        let accepted: Vec<String> = accepted_names
                            .iter()
                            .map(|name| format!("`{}`", bounded_arg_field(name)))
                            .collect();
                        if accepted.is_empty() {
                            errors.push("unknown argument".to_owned());
                        } else if accepted.len() == 1 {
                            errors.push(format!("unknown argument; it takes {}", accepted[0]));
                        } else {
                            let last = accepted.len() - 1;
                            errors.push(format!(
                                "unknown argument; it takes {} and {}",
                                accepted[..last].join(", "),
                                accepted[last]
                            ));
                        }
                    }
                    Some(additional) if additional.is_object() => {
                        check_schema(additional, item, &child_path, errors);
                    }
                    _ => {}
                },
            }
        }
    }
}

/// Whether a value matches a schema, without collecting diagnostics (for `oneOf`).
fn check_schema_silent(schema: &Value, value: &Value) -> bool {
    let mut errors = Vec::new();
    check_schema(schema, value, "value", &mut errors);
    errors.is_empty()
}
