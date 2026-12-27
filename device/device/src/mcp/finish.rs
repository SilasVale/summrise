//! The end of a call: its audit half, its journal row and the answer the frame carries.
//!
//! Extracted from `mcp/call.rs` (the finish cluster). `finish_invocation` stays `pub(super)`
//! because `execute_call` calls it; the helpers only it uses are private to this module.

use rmcp::model::{CallToolResult, ContentBlock};
use serde_json::{json, Value};
use summrise_core::{Holder, HolderKind, RowKind, SessionRef, TaskId, TxnId};

use super::action_card::CardFinish;
use super::audit_summary::EndLineFacts;
use super::call::{refusal_facts, CallAudit};
use super::media::CapabilityAnswer;
use super::refusal::{RefusalKey, RefusalRecord};
use super::task_lifecycle::{bind_current, clear_current};
use super::{
    close_browser_session_on_end, end_line_facts, rate_limited_data, rate_limited_message,
    row_kind_name, Arrival, AuditIdentity, CallFailure, DeviceServer, ToolError, TxnResolution,
};

/// What a task-ending browser-page sweep did: pages it closed (or found already gone), pages it
/// deliberately left open (`kept`), and close failures (`failed`). Only pages that really closed
/// become `closed` task sessions; kept/failed sessions stay `open` and are reported honestly.
#[derive(Default)]
pub(super) struct BrowserCloseReport {
    pub(super) closed: Vec<String>,
    pub(super) kept: Vec<Value>,
    pub(super) failed: Vec<Value>,
}

impl BrowserCloseReport {
    pub(super) fn is_empty(&self) -> bool {
        self.closed.is_empty() && self.kept.is_empty() && self.failed.is_empty()
    }

    pub(super) fn to_json(&self) -> Value {
        json!({
            "closed": self.closed,
            "kept": self.kept,
            "failed": self.failed,
        })
    }
}

/// The run id a `runs.exec` call created, replayed or stopped: it is in the success answer, the
/// executed-failure data, or the cancelled/timeout refusal data. No other tool attributes a run.
fn run_id_of_result(tool: &str, result: &Result<String, ToolError>) -> Option<String> {
    if tool != "runs.exec" {
        return None;
    }
    let id = match result {
        Ok(text) => {
            let value: Value = serde_json::from_str(text).ok()?;
            value.get("id")?.as_str()?.to_owned()
        }
        Err(ToolError::ExecutedFailure { data, .. }) => data.get("id")?.as_str()?.to_owned(),
        Err(ToolError::Declined {
            data: Some(data), ..
        }) => data.get("run_id")?.as_str()?.to_owned(),
        Err(_) => return None,
    };
    Some(id)
}

/// A bounded, single-line browser error for the task-end answer; never a page body or path.
fn bounded_browser_error(error: &crate::capabilities::browser::BrowserError) -> String {
    error
        .to_string()
        .chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .take(200)
        .collect()
}

impl DeviceServer {
    /// Write the outcome of the one capability call: its audit half, its journal row and answer.
    #[allow(clippy::too_many_arguments)]
    pub(super) async fn finish_invocation(
        &self,
        audit: &CallAudit<'_>,
        result: Result<CapabilityAnswer, ToolError>,
        session: Option<&str>,
        resolution: &TxnResolution,
        admitted: &Option<TxnId>,
        _action: Option<&str>,
        purpose: Option<&str>,
        subject: Option<Value>,
    ) -> (Result<CallToolResult, CallFailure>, Option<u64>) {
        let CallAudit {
            id,
            name,
            arrival,
            peer,
            token_id,
            trace,
            started_ms,
            ..
        } = *audit;
        let now_ms = crate::http::now_ms();
        let duration_ms = now_ms.saturating_sub(started_ms).max(0) as u64;
        // Media/caps shaping has already produced the content blocks (if any) and the text the
        // audit/cards read; the rest of the finish path sees the same `Result<String, ToolError>`
        // it always has.
        let (mut result, answer_content): (Result<String, ToolError>, Option<Vec<ContentBlock>>) =
            match result {
                Ok(answer) => (Ok(answer.text), answer.content),
                Err(error) => (Err(error), None),
            };
        // F4/F3: a task-attributed terminal session is attached to its task before the call is
        // reported as a success. If the attach cannot happen (e.g. two concurrent creates raced
        // the per-task cap), the session is closed again and the call answers the task error;
        // `task.session` is only published for a session that is really in the task's record.
        let mut attached_create: Option<String> = None;
        if name == "terminal.create" {
            if let (Ok(text), Some(task)) = (&result, resolution.task.as_ref()) {
                let created = serde_json::from_str::<Value>(text)
                    .ok()
                    .and_then(|answer| answer.get("id").and_then(Value::as_str).map(str::to_owned));
                if let Some(created) = created {
                    match self.txns.attach_session(
                        &task.id,
                        &SessionRef::new(created.as_str()),
                        "terminal",
                        "terminal.create",
                        audit.holder,
                        now_ms,
                    ) {
                        Ok(()) => attached_create = Some(created),
                        Err(error) => {
                            if let Some(session_id) =
                                crate::capabilities::terminal::SessionId::parse(&created)
                            {
                                let _ = self.terminal.close_with_txn_quiet(&session_id).await;
                            }
                            result = Err(ToolError::Declined {
                                kind: error.code(),
                                message: error.message(name),
                                data: Some(error.data()),
                            });
                        }
                    }
                }
            }
        }
        // Runs: one Run is one task Session. A `runs.exec` under a task (explicit, inherited or
        // auto) attributes the run it created, replayed or stopped to that task before the call
        // is reported, whatever the run's exit status; `task.end` keeps run sessions. A replay
        // of a run this task already holds is idempotent and emits no duplicate `task.session`.
        let run_id = run_id_of_result(name, &result);
        if let (Some(run_id), Some(task)) = (run_id.as_deref(), resolution.task.as_ref()) {
            let session_id = format!("run:{run_id}");
            let already = self
                .txns
                .task(&task.id)
                .is_some_and(|current| current.sessions.contains_key(session_id.as_str()));
            if self
                .txns
                .attach_session(
                    &task.id,
                    &SessionRef::new(session_id.as_str()),
                    "run",
                    "runs.exec",
                    audit.holder,
                    now_ms,
                )
                .is_ok()
                && !already
            {
                let _ = super::publish_task_event(
                    self.bus.as_deref(),
                    "task.session",
                    subject.as_ref(),
                    Some(trace),
                    json!({
                        "task_id": task.id.as_str(),
                        "state": "open",
                        "session_id": session_id,
                        "kind": "run",
                        "target": run_id,
                        "tool": "runs.exec",
                        "started_at_ms": now_ms,
                        "call": trace,
                    }),
                );
            }
        }
        match result {
            Ok(mut text) => {
                let mut end_identity = audit.audit_identity();
                let created_session: Option<String> = if name == "terminal.create" {
                    serde_json::from_str::<Value>(&text)
                        .ok()
                        .and_then(|answer| {
                            answer.get("id").and_then(Value::as_str).map(str::to_owned)
                        })
                } else {
                    None
                };
                if end_identity.session.is_none() {
                    end_identity.session = session.or(created_session.as_deref());
                }
                // `task.begin` mints a task id in dispatch: its end row and its card carry the
                // answered id, and the task's own transaction joins them.
                let answer_task: Option<TaskId> = if name == "task.begin" {
                    serde_json::from_str::<Value>(&text)
                        .ok()
                        .and_then(|answer| {
                            answer
                                .get("task_id")
                                .and_then(Value::as_str)
                                .and_then(TaskId::parse)
                        })
                } else {
                    None
                };
                if let Some(task_id) = &answer_task {
                    end_identity.task_id = Some(task_id.as_str());
                    // A4: the target row names the task `task.begin` actually minted.
                    if let Some(capture) = &audit.task_capture {
                        capture.set(task_id);
                    }
                }
                // A `task.*` call's end row joins the task's transaction (like `txn.begin`'s end
                // row joins its minted transaction).
                let end_carried =
                    if let Some(task_id) = answer_task.as_ref().or(audit.task_id.as_ref()) {
                        self.txns
                            .task(task_id)
                            .map(|task| task.txn.clone())
                            .or_else(|| resolution.carried.clone())
                    } else {
                        resolution.carried.clone()
                    };
                let (facts, ended_txn) = self
                    .finish_call(
                        id,
                        name,
                        &text,
                        session,
                        arrival,
                        peer,
                        token_id,
                        end_carried.as_ref(),
                        &end_identity,
                        duration_ms,
                    )
                    .await;
                // Task binding side effects: `task.begin` makes the new task the connection's /
                // holder's current task; `task.end` clears it; a task-bound terminal session is
                // attached (created) or closed on the task and announced as `task.session`.
                let mut attached_browser: Option<String> = None;
                match name {
                    "task.begin" => {
                        // A key replay returns the current record: bind only a running task this
                        // holder effectively holds; an ended or handed-over replay never becomes
                        // the connection's current task.
                        if let Some(task_id) = &answer_task {
                            let bindable = self.txns.task(task_id).is_some_and(|task| {
                                task.state == summrise_core::TaskState::Running
                                    && task.effective_holder() == audit.holder
                                    && !task.paused
                            });
                            if bindable {
                                bind_current(
                                    audit.session_handle.as_ref(),
                                    audit.holder,
                                    task_id,
                                    &self.txns,
                                );
                            }
                        }
                    }
                    "task.end" => {
                        if let Some(task_id) = &audit.task_id {
                            clear_current(
                                audit.session_handle.as_ref(),
                                audit.holder,
                                task_id,
                                &self.txns,
                            );
                        }
                        // Browser pages close on task end (contract §3/D9); terminals and runs
                        // stay live for operator cleanup. Pages the operator holds after a partial
                        // handback stay open on an AI end, and close failures stay open and are
                        // reported in the receipt; each page that really closed is announced.
                        // `task.end` names its task in arguments (`task_id`), not by being
                        // bound to it: the answer's `task_id` is the authoritative id, with the
                        // call binding as fallback for a malformed/absent receipt.
                        let mut receipt = serde_json::from_str::<Value>(&text).ok();
                        let task_id = receipt
                            .as_ref()
                            .and_then(|answer| answer.get("task_id").and_then(Value::as_str))
                            .and_then(TaskId::parse)
                            .or_else(|| audit.task_id.clone())
                            .or_else(|| resolution.task.as_ref().map(|task| task.id.clone()));
                        if let Some(task_id) = task_id {
                            let report = self
                                .close_task_browser_sessions(
                                    &task_id,
                                    audit.holder,
                                    true,
                                    subject.as_ref(),
                                    Some(trace),
                                    "task.end",
                                )
                                .await;
                            if !report.is_empty() {
                                if let Some(receipt) = receipt.as_mut() {
                                    if receipt.is_object() {
                                        receipt["browser_pages"] = report.to_json();
                                        text = receipt.to_string();
                                    }
                                }
                            }
                        }
                    }
                    "terminal.create" => {
                        if let (Some(task), Some(created)) =
                            (resolution.task.as_ref(), attached_create.as_ref())
                        {
                            let _ = super::publish_task_event(
                                self.bus.as_deref(),
                                "task.session",
                                subject.as_ref(),
                                Some(trace),
                                json!({
                                    "task_id": task.id.as_str(),
                                    "state": "open",
                                    "session_id": created,
                                    "kind": "terminal",
                                    "tool": "terminal.create",
                                    "started_at_ms": now_ms,
                                    "call": trace,
                                }),
                            );
                        }
                    }
                    "terminal.close" => {
                        if let Some(session_id) = audit.identity.session {
                            if let Some((task_id, opened)) =
                                self.txns.close_task_session(&SessionRef::new(session_id))
                            {
                                let _ = super::publish_task_event(
                                    self.bus.as_deref(),
                                    "task.session",
                                    subject.as_ref(),
                                    Some(trace),
                                    json!({
                                        "task_id": task_id.as_str(),
                                        "state": "closed",
                                        "session_id": session_id,
                                        "kind": "terminal",
                                        "tool": "terminal.close",
                                        "started_at_ms": opened.started_at_ms,
                                        "call": trace,
                                    }),
                                );
                            }
                        }
                    }
                    "browser.open" => {
                        if let Some(task) = resolution.task.as_ref() {
                            let target =
                                serde_json::from_str::<Value>(&text)
                                    .ok()
                                    .and_then(|answer| {
                                        answer.get("target").and_then(|target| {
                                            target
                                                .as_str()
                                                .or_else(|| {
                                                    target.get("id").and_then(Value::as_str)
                                                })
                                                .map(str::to_owned)
                                        })
                                    });
                            if let Some(target) = target {
                                let session_id = format!("browser:{target}");
                                if self
                                    .txns
                                    .attach_session(
                                        &task.id,
                                        &SessionRef::new(session_id.as_str()),
                                        "browser",
                                        "browser.open",
                                        audit.holder,
                                        now_ms,
                                    )
                                    .is_ok()
                                {
                                    let _ = super::publish_task_event(
                                        self.bus.as_deref(),
                                        "task.session",
                                        subject.as_ref(),
                                        Some(trace),
                                        json!({
                                            "task_id": task.id.as_str(),
                                            "state": "open",
                                            "session_id": session_id,
                                            "kind": "browser",
                                            "tool": "browser.open",
                                            "started_at_ms": now_ms,
                                            "call": trace,
                                        }),
                                    );
                                    attached_browser = Some(target);
                                }
                            }
                        }
                    }
                    _ => {}
                }
                let payload =
                    Self::finished_payload(audit, &facts, ended_txn.as_ref(), purpose, &text);
                self.finish_card(
                    audit,
                    if facts.ok { "completed" } else { "failed" },
                    facts.ok,
                    facts.error_kind,
                    duration_ms,
                    CardFinish {
                        task_id: answer_task.or_else(|| audit.task_id.clone()),
                        session_id: attached_create
                            .clone()
                            .or(attached_browser.clone())
                            .or(created_session.clone()),
                        window: attached_create
                            .as_ref()
                            .or(created_session.as_ref())
                            .map(|id| format!("terminal:{id}"))
                            .or_else(|| {
                                attached_browser
                                    .as_ref()
                                    .map(|target| format!("browser:{target}"))
                            }),
                        ..Default::default()
                    },
                );
                let seq = self.publish_call_event("call.finished", trace, subject, payload);
                let content = match answer_content {
                    Some(blocks) => blocks,
                    None => vec![ContentBlock::text(text)],
                };
                (Ok(CallToolResult::success(content)), seq)
            }
            // D9: a call stopped by the caller's deadline or disconnect is not a permission
            // refusal. Its audit end row carries `cancelled`/`timeout`, the refusal limiter is
            // untouched, and the journal gets `call.finished` with `state: "cancelled"` (never
            // `call.denied`; nothing is invoked after the drop guard).
            Err(ToolError::Declined {
                kind,
                message,
                data,
            }) if matches!(kind, "cancelled" | "timeout") => {
                let mut end_identity = audit.audit_identity();
                if end_identity.session.is_none() {
                    end_identity.session = session;
                }
                self.audit_end_enriched(
                    id,
                    false,
                    Some(kind),
                    arrival,
                    peer,
                    token_id,
                    None,
                    None,
                    resolution.carried.as_ref(),
                    &end_identity,
                    duration_ms,
                    result_word(Some(kind)),
                )
                .await;
                let cause = data
                    .as_ref()
                    .and_then(|data| data.get("cause"))
                    .and_then(Value::as_str);
                let may_have_run = data
                    .as_ref()
                    .and_then(|data| data.get("may_have_run"))
                    .and_then(Value::as_bool);
                let mut payload = json!({
                    "tool": audit.name,
                    "door": audit.arrival.as_str(),
                    "ok": false,
                    "state": "cancelled",
                    "error_kind": kind,
                    "title": audit.title,
                    "row_kind": row_kind_name(RowKind::of_row(
                        audit.name,
                        audit.action,
                        "call.finished"
                    )),
                });
                Self::add_attribution(&mut payload, audit, resolution.carried.as_ref());
                if let Some(cause) = cause {
                    payload["cause"] = json!(cause);
                }
                if let Some(may_have_run) = may_have_run {
                    payload["may_have_run"] = json!(may_have_run);
                }
                self.finish_card(
                    audit,
                    "cancelled",
                    false,
                    Some(kind),
                    duration_ms,
                    CardFinish {
                        task_id: audit.task_id.clone(),
                        session_id: audit.identity.session.map(str::to_owned),
                        ..Default::default()
                    },
                );
                let seq = self.publish_call_event("call.finished", trace, subject, payload);
                let data = data.unwrap_or_else(|| {
                    json!({
                        "code": kind,
                        "cause": if kind == "timeout" { "deadline" } else { "cancelled" },
                        "cancelled": true,
                        "may_have_run": false,
                        "state": "cancelled",
                        "tool": audit.name,
                        "call": trace,
                    })
                });
                (Err(CallFailure::RefusedNamed(message, data)), seq)
            }
            Err(ToolError::Declined {
                kind,
                message,
                data,
            }) => {
                let mut end_identity = audit.audit_identity();
                if end_identity.session.is_none() {
                    end_identity.session = session;
                }
                // O9 refusal storm control: the capability declined before any side effect. Count
                // the refusal; over budget the answer becomes `rate_limited` (the begin line is
                // already on disk, so the end row carries `rate_limited` and the pair stays whole).
                let (written_kind, limited) = self
                    .count_refusal_or_limit(audit, kind, &end_identity, now_ms)
                    .await;
                self.record_failed_call(
                    id,
                    written_kind,
                    arrival,
                    peer,
                    token_id,
                    resolution.carried.as_ref(),
                    admitted.as_ref(),
                    &end_identity,
                    duration_ms,
                )
                .await;
                if let Some((message, data)) = limited {
                    self.finish_card(
                        audit,
                        "denied",
                        false,
                        Some("rate_limited"),
                        duration_ms,
                        CardFinish::default(),
                    );
                    return (Err(CallFailure::RefusedNamed(message, data)), None);
                }
                self.finish_card(
                    audit,
                    "denied",
                    false,
                    Some(kind),
                    duration_ms,
                    CardFinish::default(),
                );
                let seq = self.publish_call_event(
                    "call.denied",
                    trace,
                    subject,
                    Self::denied_payload(audit, kind, resolution.carried.as_ref()),
                );
                let failure = match data {
                    Some(data) => CallFailure::RefusedNamed(message, data),
                    None => CallFailure::Refused(message),
                };
                (Err(failure), seq)
            }
            Err(error) => {
                let (kind, message, data, named): (&'static str, String, Option<Value>, bool) =
                    match error {
                        ToolError::Arguments(message) => ("arguments", message, None, false),
                        ToolError::ArgumentsNamed { message, data } => {
                            ("arguments", message, Some(data), true)
                        }
                        ToolError::Refused(message) => ("refused", message, None, false),
                        ToolError::ExecutedFailure { message, data } => {
                            ("executed_failure", message, Some(data), false)
                        }
                        ToolError::Internal(message) => ("internal", message, None, false),
                        ToolError::Declined { .. } => unreachable!("handled above"),
                    };
                let mut end_identity = audit.audit_identity();
                if end_identity.session.is_none() {
                    end_identity.session = session;
                }
                // An executed failure ran a side effect: its end row is always audited (never
                // folded into the refusal limiter) and `internal` is not a caller refusal. Every
                // other failure is counted against the caller+tool refusal budget.
                let (written_kind, limited) = if matches!(kind, "executed_failure" | "internal") {
                    (kind, None)
                } else {
                    self.count_refusal_or_limit(audit, kind, &end_identity, now_ms)
                        .await
                };
                self.record_failed_call(
                    id,
                    written_kind,
                    arrival,
                    peer,
                    token_id,
                    resolution.carried.as_ref(),
                    admitted.as_ref(),
                    &end_identity,
                    duration_ms,
                )
                .await;
                if let Some((message, data)) = limited {
                    self.finish_card(
                        audit,
                        "denied",
                        false,
                        Some("rate_limited"),
                        duration_ms,
                        CardFinish::default(),
                    );
                    return (Err(CallFailure::RefusedNamed(message, data)), None);
                }
                self.finish_card(
                    audit,
                    if matches!(
                        kind,
                        "arguments" | "internal" | "executed_failure" | "timeout"
                    ) {
                        "failed"
                    } else {
                        "denied"
                    },
                    false,
                    Some(kind),
                    duration_ms,
                    CardFinish::default(),
                );
                let seq = self.publish_call_event(
                    "call.denied",
                    trace,
                    subject,
                    Self::denied_payload(audit, kind, resolution.carried.as_ref()),
                );
                let failure = match (named, data) {
                    (true, Some(data)) => CallFailure::ArgumentsNamed(message, data),
                    (false, Some(data)) => CallFailure::RefusedNamed(message, data),
                    (_, None) => match kind {
                        "arguments" => CallFailure::Arguments(message),
                        "refused" => CallFailure::Refused(message),
                        "internal" => CallFailure::Internal(message),
                        _ => CallFailure::Refused(message),
                    },
                };
                (Err(failure), seq)
            }
        }
    }

    /// Close the open browser-page sessions a task holds when the task ends (AI `task.end` or
    /// the operator's end). Only an already-live browser is asked; no launch. On an AI end
    /// (`keep_operator_held`), pages the operator/console holds — or that another holder owns —
    /// are kept open, and their task sessions stay open. A page that closes (or is already gone)
    /// is marked closed and announced as `task.session`; a close error leaves the session open and
    /// is reported in the returned [`BrowserCloseReport`] for the end answer.
    pub(super) async fn close_task_browser_sessions(
        &self,
        task_id: &TaskId,
        actor: &Holder,
        keep_operator_held: bool,
        subject: Option<&Value>,
        trace: Option<&str>,
        tool: &str,
    ) -> BrowserCloseReport {
        let mut report = BrowserCloseReport::default();
        let Some(task) = self.txns.task(task_id) else {
            return report;
        };
        let sessions: Vec<(String, String)> = task
            .sessions
            .values()
            .filter(|session| session.kind == "browser" && session.state == "open")
            .filter_map(|session| {
                session
                    .id
                    .strip_prefix("browser:")
                    .map(|target| (session.id.clone(), target.to_owned()))
            })
            .collect();
        for (session_id, target) in sessions {
            if keep_operator_held {
                let owner = self.browser.owner_of(&target);
                let keep_reason = match &owner {
                    Some(owner)
                        if matches!(owner.holder.kind, HolderKind::Panel | HolderKind::Console) =>
                    {
                        Some("operator_held")
                    }
                    Some(owner) if owner.holder != *actor => Some("foreign_holder"),
                    _ => None,
                };
                if let Some(reason) = keep_reason {
                    report.kept.push(json!({
                        "session_id": session_id,
                        "target": target,
                        "reason": reason,
                    }));
                    continue;
                }
            }
            match self.browser.close_for_task_end(&target).await {
                Ok(_) => {
                    if let Some((closed_task, opened)) = self
                        .txns
                        .close_task_session(&SessionRef::new(session_id.as_str()))
                    {
                        let mut payload = json!({
                            "task_id": closed_task.as_str(),
                            "state": "closed",
                            "session_id": session_id,
                            "kind": "browser",
                            "tool": tool,
                            "started_at_ms": opened.started_at_ms,
                        });
                        if let Some(trace) = trace {
                            payload["call"] = json!(trace);
                        }
                        let _ = super::publish_task_event(
                            self.bus.as_deref(),
                            "task.session",
                            subject,
                            trace,
                            payload,
                        );
                    }
                    report.closed.push(target);
                }
                Err(error) => {
                    report.failed.push(json!({
                        "session_id": session_id,
                        "target": target,
                        "error": bounded_browser_error(&error),
                    }));
                }
            }
        }
        report
    }

    /// Record a capability refusal against the caller+tool budget, or turn it into a
    /// `rate_limited` answer when the budget is already spent.
    async fn count_refusal_or_limit(
        &self,
        audit: &CallAudit<'_>,
        kind: &'static str,
        identity: &AuditIdentity<'_>,
        now_ms: i64,
    ) -> (&'static str, Option<(String, Value)>) {
        let key = RefusalKey::for_holder(audit.holder, audit.name);
        let facts = refusal_facts(identity);
        match self.refusals.record_refusal(
            &key,
            kind,
            facts.clone(),
            identity.scope.unwrap_or("local"),
            now_ms,
        ) {
            RefusalRecord::Audited { aggregates } => {
                self.audit_refusal_aggregates(audit.name, aggregates).await;
                (kind, None)
            }
            RefusalRecord::RateLimited {
                retry_after_ms,
                aggregates,
            } => {
                self.audit_refusal_aggregates(audit.name, aggregates).await;
                (
                    "rate_limited",
                    Some((
                        rate_limited_message(audit.name, retry_after_ms),
                        rate_limited_data(audit.name, retry_after_ms, &facts),
                    )),
                )
            }
        }
    }

    /// The audit end line and transaction bookkeeping one failed capability call shares.
    #[allow(clippy::too_many_arguments)]
    async fn record_failed_call(
        &self,
        id: u64,
        kind: &'static str,
        arrival: Arrival,
        peer: Option<&str>,
        token_id: Option<&str>,
        carried: Option<&TxnId>,
        admitted: Option<&TxnId>,
        identity: &AuditIdentity<'_>,
        duration_ms: u64,
    ) {
        if let Some(txn) = admitted {
            self.txns.touch(txn, crate::http::now_ms());
            self.txns.record_failure(txn);
        }
        self.audit_end_enriched(
            id,
            false,
            Some(kind),
            arrival,
            peer,
            token_id,
            None,
            None,
            carried,
            identity,
            duration_ms,
            result_word(Some(kind)),
        )
        .await;
    }

    /// The successful call's end line and the cleanup its transaction end owns.
    ///
    /// Returns the same facts the end line was written from, so the journal half cannot disagree
    /// with the audit half.
    #[allow(clippy::too_many_arguments)]
    async fn finish_call(
        &self,
        id: u64,
        name: &str,
        text: &str,
        session: Option<&str>,
        arrival: Arrival,
        peer: Option<&str>,
        token_id: Option<&str>,
        carried: Option<&TxnId>,
        identity: &AuditIdentity<'_>,
        duration_ms: u64,
    ) -> (EndLineFacts, Option<TxnId>) {
        let facts = end_line_facts(name, text);
        let ended_txn = Self::ended_txn(name, text, carried);
        self.audit_end_enriched(
            id,
            facts.ok,
            facts.error_kind,
            arrival,
            peer,
            token_id,
            facts.outcome.as_deref(),
            facts.run_id.as_deref(),
            ended_txn.as_ref(),
            identity,
            duration_ms,
            result_word(facts.error_kind),
        )
        .await;
        // The real transaction end path: a session-bound `txn.commit`/`txn.abort` closes
        // the broker contexts that session owns right here, not on a later browser call.
        if matches!(name, "txn.commit" | "txn.abort") {
            close_browser_session_on_end(&self.browser, session).await;
        }
        (facts, ended_txn)
    }

    /// The transaction a successful call's end line names.
    ///
    /// A `txn.begin` mints its id during dispatch: its end line is the first row that can carry it.
    /// Every other call already knows its transaction.
    fn ended_txn(name: &str, text: &str, carried: Option<&TxnId>) -> Option<TxnId> {
        if name == "txn.begin" {
            serde_json::from_str::<Value>(text)
                .ok()
                .and_then(|answer| answer.get("txn").and_then(Value::as_str).map(TxnId::new))
        } else {
            carried.cloned()
        }
    }

    /// The `call.finished` journal row: the same closed-set facts the end line carries, plus the
    /// binding/attribution the `call.started` row carried (`state: "completed"`).
    fn finished_payload(
        audit: &CallAudit<'_>,
        facts: &EndLineFacts,
        ended_txn: Option<&TxnId>,
        purpose: Option<&str>,
        text: &str,
    ) -> Value {
        let mut payload = json!({
            "tool": audit.name,
            "door": audit.arrival.as_str(),
            "ok": facts.ok,
            "state": if facts.ok { "completed" } else { "failed" },
            "title": audit.title,
            "row_kind": row_kind_name(RowKind::of_row(
                audit.name,
                audit.action,
                "call.finished"
            )),
        });
        Self::add_attribution(&mut payload, audit, ended_txn);
        // The same verdict the audit end line just wrote, from the same `end_line_facts`.
        // A closed-set name only: never an answer, argument, path or secret.
        if let Some(kind) = facts.error_kind {
            payload["error_kind"] = json!(kind);
        }
        // The bounded outcome and run id come from the same facts the audit end line just used, so
        // a journal-only reader cannot invent either. `summarize_outcome` and `run_id_of` are
        // `runs.exec`-gated (the transaction state words are the one exception already sourced
        // there); no answer text is copied onto this row.
        if let Some(outcome) = facts.outcome.as_deref() {
            payload["outcome"] = json!(outcome);
        }
        if let Some(run_id) = facts.run_id.as_deref() {
            payload["run_id"] = json!(run_id);
        }
        if let Some(purpose) = purpose {
            payload["purpose"] = json!(purpose);
        }
        if matches!(audit.name, "txn.commit" | "txn.abort") {
            if let Ok(mut receipt) = serde_json::from_str::<Value>(text) {
                // D11: the receipt is page-visible on `call.finished`; the internal transaction
                // id is not. Audit rows keep the full outcome.
                if let Some(object) = receipt.as_object_mut() {
                    object.remove("txn");
                }
                payload["receipt"] = receipt;
            }
        }
        payload
    }
}

/// The closed outcome word one `end` row carries: `"ok"`, `"refused"` or `"error"`.
///
/// A refusal is a closed call-level answer (`session_not_owned`, `txn_*`, `session_required`,
/// `not_goal_writer`, `unknown_session`, `rate_limited`, ...); an error is an argument, internal
/// or executed failure. The bounded one-line `outcome` summary is unchanged for every row that
/// has one; on failures with no summary it falls back to this word.
fn result_word(error_kind: Option<&str>) -> &'static str {
    match error_kind {
        None => "ok",
        Some("arguments" | "internal" | "executed_failure" | "timeout") => "error",
        Some("cancelled") => "refused",
        Some(_) => "refused",
    }
}
