//! C binding: how one tool call is tied to a Task (operator decision D4 = C), and the scope
//! resolution it replaces in the MCP call path.
//!
//! Resolution order (design §3, D4/D6/D9):
//! 1. `task.*` control tools never resolve or auto-create a task; `task.begin` rejects
//!    `_meta.summrise.task` (the caller's `-32602` check lives in `call.rs`).
//! 2. An explicit `_meta.summrise.task` names the task; a malformed id is `task_unknown`.
//! 3. A named terminal session's attribution binds the call: a task-owned session is usable only
//!    by the task's effective holder (`session_not_owned`), and an explicit task that differs is
//!    `task_session_mismatch`.
//! 4. An explicit legacy `txn` argument or a session-bound legacy transaction keeps the legacy
//!    path (`resolve_txn`/`admit_txn`), preserving the retained page-bridge and existing tests.
//!    An explicit task beside a legacy transaction is `task_session_mismatch`.
//! 5. Otherwise an AI call (not a page/operator door) rides the connection/holder-current task;
//!    with none, an ad-hoc `origin=auto` task is begun from the tool plus its scrubbed arguments.
//! 6. A page/operator call (`HolderKind::Panel` or `Page`) never auto-creates a task: it stays on
//!    the legacy path, which is the page bridge's behaviour before the Task API existed.
//! 7. A task-bound call runs the task's state/ownership/pause rules, validates `plan_step`,
//!    records `current_step`, renews `last_activity_ms`, attaches an unbound own session on its
//!    first task-bound call, and clears `ai_detached` on the first call that resumes the task.
//!
//! Browser targets and runs are explicit typed hooks here (always `None` until their registries
//! carry attribution); terminal sessions are attributed today.

use serde_json::{json, Map, Value};
use summrise_core::registry as core_registry;
use summrise_core::task::{TaskOrigin, TaskState, MAX_TASK_SESSIONS};
use summrise_core::{
    may_operate_session, ClientAttribution, Holder, HolderKind, SessionRef, TaskId, TxnId,
    TxnPolicy, WORKING_TXN_ARG,
};

use super::action_card::auto_task_title;
use super::call_meta::{CallMeta, PlanStepMeta};
use super::session::SessionHandle;
use super::{publish_task_event, record_task_expiry, DeviceServer, TxnResolution};
use crate::capabilities::terminal::SessionId;
use crate::remote::CallControl;
use crate::txns::TASK_CAPACITY_REASON;
use crate::txns::{check_task_owner, Task, TaskError};

/// Whether a holder is a page/operator door: a page call never auto-creates a task and is exempt
/// from the AI pause rule (D11: operator control stays on the local page).
pub(super) fn is_operator(holder: &Holder) -> bool {
    matches!(
        holder.kind,
        HolderKind::Panel | HolderKind::Page | HolderKind::Console
    )
}

/// Whether a holder keeps the pre-Task resolution path for calls with no explicit task: the
/// operator surfaces (`panel`, `page`, legacy `console`) and the legacy client doors (`grant`,
/// `mesh`, a token without a hostless caller id). Only the AI doors — the install `/mcp` client
/// and hostless fleet tokens — get a connection/holder-current task and an ad-hoc auto task for
/// bare calls. This keeps the retained legacy transaction tests and old console bridge intact
/// while the Task API is the one language for AI clients.
pub(super) fn auto_task_excluded(holder: &Holder) -> bool {
    match holder.kind {
        HolderKind::Panel
        | HolderKind::Page
        | HolderKind::Console
        | HolderKind::Grant
        | HolderKind::Mesh => true,
        HolderKind::Token => holder.caller_device_id().is_none(),
        HolderKind::Install => false,
    }
}

/// The inputs one call's scope resolution reads.
pub(super) struct ScopeInput<'a> {
    pub(super) name: &'a str,
    pub(super) arguments: &'a Map<String, Value>,
    pub(super) holder: &'a Holder,
    /// This call's cancellation control: a call already cancelled by its session closing (or an
    /// explicit cancel) must not clear another connection's `ai_detached` on its way out.
    pub(super) control: &'a CallControl,
    pub(super) meta: &'a CallMeta,
    pub(super) current: Option<TaskId>,
    pub(super) client: Option<&'a ClientAttribution>,
    pub(super) trace: &'a str,
    pub(super) subject: Option<&'a Value>,
    pub(super) session_handle: Option<&'a SessionHandle>,
    /// Whether this call arrived through an AI door (the v2.2.16 hard contract: no auto task;
    /// non-ambient work with no running task is refused `task_required`).
    pub(super) enforce_contract: bool,
}

/// A refusal decided during scope resolution, before `authorize`/`admit`.
pub(super) struct ScopeRefusal {
    pub(super) kind: &'static str,
    pub(super) message: String,
    pub(super) data: Option<Value>,
    pub(super) task_id: Option<TaskId>,
    pub(super) plan_step: Option<usize>,
    pub(super) counted: Option<TxnId>,
    pub(super) carried: Option<TxnId>,
}

impl ScopeRefusal {
    fn plain(name: &str, kind: &'static str, detail: &str, data: Option<Value>) -> ScopeRefusal {
        ScopeRefusal {
            kind,
            message: format!("{name}: {kind}: {detail}"),
            data,
            task_id: None,
            plan_step: None,
            counted: None,
            carried: None,
        }
    }

    fn session_not_owned(name: &str, session: &str, task_id: Option<TaskId>) -> ScopeRefusal {
        ScopeRefusal {
            kind: "session_not_owned",
            message: format!(
                "{name}: session_not_owned: session {session} belongs to another holder; only \
                 the holder that opened it may read, write, resize, close or screen it — open \
                 your own session with `terminal.create` and use that id"
            ),
            data: None,
            task_id: task_id.clone(),
            plan_step: None,
            counted: None,
            carried: None,
        }
    }

    fn from_task(
        name: &str,
        task: &Task,
        error: TaskError,
        meta: &CallMeta,
        counted: bool,
    ) -> ScopeRefusal {
        let plan_step = valid_step(meta, task);
        let counted = counted.then(|| task.txn.clone());
        let carried = Some(task.txn.clone());
        ScopeRefusal {
            kind: error.code(),
            message: error.message(name),
            data: Some(error.data()),
            task_id: Some(task.id.clone()),
            plan_step,
            counted,
            carried,
        }
    }

    fn plan_step_invalid(name: &str, task: &Task, plan_steps: usize) -> ScopeRefusal {
        ScopeRefusal {
            kind: "plan_step_invalid",
            message: format!(
                "{name}: plan_step_invalid: _meta.summrise.plan_step must name one of this \
                 task's {plan_steps} plan step(s), 0-based"
            ),
            data: Some(json!({
                "code": "plan_step_invalid",
                "plan_steps": plan_steps,
            })),
            task_id: Some(task.id.clone()),
            plan_step: None,
            counted: Some(task.txn.clone()),
            carried: Some(task.txn.clone()),
        }
    }

    /// The owner paused all AI work: answer `operator_paused` before asking the caller to begin
    /// a task (`task.begin` is paused too — the model must stop and tell the owner).
    fn operator_paused(name: &str) -> ScopeRefusal {
        ScopeRefusal {
            kind: "operator_paused",
            message: format!(
                "{name}: operator_paused: the operator paused all AI work on this device; it \
                 resumes only when the operator resumes it"
            ),
            data: Some(json!({
                "code": "operator_paused",
                "scope": "all",
                "retryable": true,
                "retry_after_ms": 1000,
                "hint": "The owner paused AI work. Do not retry; stop and tell the owner.",
            })),
            task_id: None,
            plan_step: None,
            counted: None,
            carried: None,
        }
    }

    /// A7 hard contract: a non-ambient call on an AI door with no running task. The sentence is
    /// the documented model-readable one; `data` carries the executable `task.begin` next step.
    fn task_required() -> ScopeRefusal {
        ScopeRefusal {
            kind: "task_required",
            message: super::contract::TASK_REQUIRED_MESSAGE.to_owned(),
            data: Some(super::contract::task_required_data()),
            task_id: None,
            plan_step: None,
            counted: None,
            carried: None,
        }
    }

    fn no_plan_step(name: &str) -> ScopeRefusal {
        ScopeRefusal {
            kind: "plan_step_invalid",
            message: format!(
                "{name}: plan_step_invalid: _meta.summrise.plan_step needs a task with a plan; \
                 this call has no task context"
            ),
            data: Some(json!({ "code": "plan_step_invalid", "plan_steps": 0 })),
            task_id: None,
            plan_step: None,
            counted: None,
            carried: None,
        }
    }

    fn mismatch(
        name: &str,
        session: Option<&SessionRef>,
        explicit: &TaskId,
        inherited: &TaskId,
    ) -> ScopeRefusal {
        let mut data = json!({
            "code": "task_session_mismatch",
            "task_id": explicit.as_str(),
            "inherited_task_id": inherited.as_str(),
        });
        if let Some(session) = session {
            data["session_id"] = json!(session.as_str());
        }
        ScopeRefusal {
            kind: "task_session_mismatch",
            message: format!(
                "{name}: task_session_mismatch: the session or object belongs to task \
                 {inherited}, not to the task {} this call named; name the matching task or \
                 omit _meta.summrise.task",
                explicit.as_str()
            ),
            data: Some(data),
            task_id: Some(explicit.clone()),
            plan_step: None,
            counted: None,
            carried: None,
        }
    }

    fn mismatch_other_task(name: &str, explicit: &TaskId, inherited: &TaskId) -> ScopeRefusal {
        ScopeRefusal {
            kind: "task_session_mismatch",
            message: format!(
                "{name}: task_session_mismatch: this call names task {} but also carries the \
                 binding of task {}; pass one task context",
                explicit.as_str(),
                inherited.as_str()
            ),
            data: Some(json!({
                "code": "task_session_mismatch",
                "task_id": explicit.as_str(),
                "inherited_task_id": inherited.as_str(),
            })),
            task_id: Some(explicit.clone()),
            plan_step: None,
            counted: None,
            carried: None,
        }
    }

    fn mismatch_legacy(name: &str, task: &TaskId) -> ScopeRefusal {
        ScopeRefusal {
            kind: "task_session_mismatch",
            message: format!(
                "{name}: task_session_mismatch: a call cannot ride both a task ({}) and an \
                 explicit legacy transaction; pass one context",
                task.as_str()
            ),
            data: Some(json!({
                "code": "task_session_mismatch",
                "task_id": task.as_str(),
            })),
            task_id: Some(task.clone()),
            plan_step: None,
            counted: None,
            carried: None,
        }
    }
}

/// The in-plan step index a `plan_step` meta names, when valid (used for audit rows on refusals).
fn valid_step(meta: &CallMeta, task: &Task) -> Option<usize> {
    match meta.plan_step {
        PlanStepMeta::Step(step) => task
            .plan
            .as_ref()
            .filter(|plan| step < plan.len())
            .map(|_| step),
        _ => None,
    }
}

/// The session argument a tool names, as a `SessionRef` (the same reading `resolve_txn` uses).
fn named_session(name: &str, arguments: &Map<String, Value>) -> Option<SessionRef> {
    core_registry::session_arg(name)
        .and_then(|argument| arguments.get(argument))
        .and_then(Value::as_str)
        .map(SessionRef::new)
}

/// Whether the tool's named session is ownership-checked before transaction resolution (O9).
fn ownership_checked(name: &str) -> bool {
    matches!(
        name,
        "terminal.read"
            | "terminal.write"
            | "terminal.resize"
            | "terminal.close"
            | "terminal.screen"
            | "txn.begin"
    )
}

/// Bind a task as the connection's (rmcp) or holder's (stateless) current task.
pub(super) fn bind_current(
    session: Option<&SessionHandle>,
    holder: &Holder,
    task: &TaskId,
    txns: &crate::txns::TxnRegistry,
) {
    match session {
        Some(handle) => {
            let mut state = handle.lock().unwrap_or_else(|poison| poison.into_inner());
            state.current_task = Some(task.clone());
        }
        None => txns.set_holder_current(holder, task),
    }
}

/// Clear the connection's or holder's current task when it names the task that just ended.
pub(super) fn clear_current(
    session: Option<&SessionHandle>,
    holder: &Holder,
    task: &TaskId,
    txns: &crate::txns::TxnRegistry,
) {
    match session {
        Some(handle) => {
            let mut state = handle.lock().unwrap_or_else(|poison| poison.into_inner());
            if state.current_task.as_ref() == Some(task) {
                state.current_task = None;
            }
        }
        None => txns.clear_holder_current(holder, task),
    }
}

impl DeviceServer {
    /// Resolve one call's Task/legacy scope; see the module comment for the order.
    pub(super) async fn resolve_scope(
        &self,
        input: &ScopeInput<'_>,
    ) -> Result<TxnResolution, ScopeRefusal> {
        let name = input.name;
        let holder = input.holder;
        let now = crate::http::now_ms();

        // 1. Task control tools: no task context resolution, no auto-task. `txn.*` stays on the
        //    legacy resolution below (so its own `txn` argument still resolves its audit row).
        //    `task.begin`'s `_meta.task` rejection is the caller's `-32602` check.
        if name.starts_with("task.") {
            let policy = core_registry::txn_policy(name).unwrap_or(TxnPolicy::ExemptRead);
            return Ok(empty_resolution(
                policy,
                named_session(name, input.arguments),
            ));
        }

        // 2. Explicit `_meta.summrise.task`: parse and look up later.
        let explicit_task = match &input.meta.task {
            None => None,
            Some(raw) => match TaskId::parse(raw) {
                Some(id) => Some(id),
                None => {
                    return Err(ScopeRefusal::plain(
                        name,
                        "task_unknown",
                        "the _meta.summrise.task value is not a task id this device mints \
                         (task-<device16>-<boot>-<seq>); if the machine restarted, its live \
                         tasks were reset — begin a new one with `task.begin`",
                        Some(json!({ "code": "task_unknown" })),
                    ))
                }
            },
        };

        let session = named_session(name, input.arguments);
        let terminal_session_id = session.as_ref().and_then(|s| SessionId::parse(s.as_str()));
        // `terminal.goal` keeps its own writer rule (`not_goal_writer`): it does not inherit a
        // task from its named session (an explicit `_meta.task` still binds it).
        let inherited_task = if name == "terminal.goal" {
            None
        } else {
            session.as_ref().and_then(|s| self.txns.session_task(s))
        };

        // 3. A task-owned session is usable only by its task's effective holder. Task ownership
        //    takes precedence over the legacy session-holder rule: the effective holder (e.g. the
        //    operator after handover) may operate the task's sessions even though the registry
        //    session was opened by the AI holder; the former owner is told the task was handed
        //    over, and everyone else is refused as not owning the session.
        let mut task_owned_by_caller = false;
        if let Some(task_id) = &inherited_task {
            if let Some(task) = self.txns.task(task_id) {
                if task.effective_holder() != holder {
                    if task.handed_to.is_some() && task.by == *holder {
                        return Err(ScopeRefusal::from_task(
                            name,
                            &task,
                            TaskError::HandedOver,
                            input.meta,
                            false,
                        ));
                    }
                    // F3a: the operator's own doors may operate a paused task's sessions — pause
                    // is the operator's state and page calls are exempt from it. Handed-over tasks
                    // are already covered by `effective_holder == panel`; the former AI owner of
                    // a handed-over task was refused above.
                    let operator_on_paused =
                        task.paused && task.state == TaskState::Running && holder.is_owner_door();
                    if !operator_on_paused {
                        return Err(ScopeRefusal::session_not_owned(
                            name,
                            session.as_ref().map(SessionRef::as_str).unwrap_or(""),
                            Some(task_id.clone()),
                        ));
                    }
                }
                task_owned_by_caller = true;
            }
        }
        if ownership_checked(name) && !task_owned_by_caller {
            if let (Some(session_ref), Some(session_id)) = (&session, &terminal_session_id) {
                if let Some(owner) = self.terminal.holder_of(session_id) {
                    if !may_operate_session(&owner, holder) {
                        return Err(ScopeRefusal::session_not_owned(
                            name,
                            session_ref.as_str(),
                            inherited_task.clone(),
                        ));
                    }
                }
            }
        }

        // 4. The legacy context: `txn.*` tools always; an explicit `txn` argument on any other
        //    tool (a stray argument on exempt reads is still a legacy context, stripped below); a
        //    session-bound legacy transaction; or the holder's legacy device-scope slot. Implicit
        //    slot fallbacks never override an explicit `_meta.summrise.task`.
        let legacy_tool = name.starts_with("txn.");
        if legacy_tool {
            if let Some(task) = explicit_task {
                return Err(ScopeRefusal::mismatch_legacy(name, &task));
            }
        }
        let policy = core_registry::txn_policy(name).unwrap_or(TxnPolicy::Required);
        let explicit_legacy = if !legacy_tool {
            match input.arguments.get(WORKING_TXN_ARG) {
                None | Some(Value::Null) => None,
                Some(Value::String(txn)) if !txn.is_empty() => Some(TxnId::new(txn)),
                Some(_) => {
                    return Err(ScopeRefusal::plain(
                        name,
                        "txn_unknown",
                        "the `txn` argument must be a transaction id string",
                        None,
                    ))
                }
            }
        } else {
            None
        };
        let legacy_session_txn = session.as_ref().and_then(|s| self.txns.working_on(s));
        let legacy_device_txn = self.txns.working_device_scope(holder);
        let has_implicit_legacy = legacy_session_txn.is_some() || legacy_device_txn.is_some();

        // 5. Choose the task context, or fall to the legacy/page path.
        // Whether the task below came from the connection/holder-current slot (a bare AI call
        // that may rotate its full automatic task) rather than an explicit/inherited binding.
        let mut from_current = false;
        let mut task_id: Option<TaskId> = match (&explicit_task, &inherited_task) {
            (Some(explicit), Some(inherited)) if explicit != inherited => {
                return Err(ScopeRefusal::mismatch(
                    name,
                    session.as_ref(),
                    explicit,
                    inherited,
                ))
            }
            (Some(explicit), _) => {
                if explicit_legacy.is_some() {
                    return Err(ScopeRefusal::mismatch_legacy(name, explicit));
                }
                Some(explicit.clone())
            }
            (None, Some(inherited)) => {
                // A legacy `txn.begin {session}` on a task-owned session keeps working while the
                // task is running and the caller effectively holds it: the legacy session
                // transaction wins for that call (retained session/run/txn tests). Ended,
                // paused or handed-over tasks refuse through the task rules first.
                if explicit_legacy.is_none() && legacy_session_txn.is_some() {
                    if let Some(task) = self.txns.task(inherited) {
                        if let Err(error) = check_task_owner(&task, holder) {
                            let counted = matches!(error, TaskError::Paused { .. });
                            return Err(ScopeRefusal::from_task(
                                name, &task, error, input.meta, counted,
                            ));
                        }
                    }
                    if !matches!(input.meta.plan_step, PlanStepMeta::Absent) {
                        return Err(ScopeRefusal::no_plan_step(name));
                    }
                    // F3b: only the legacy transaction's own holder rides it. A session txn the
                    // former AI owner began must not block the task's effective holder (the
                    // operator after handover): that holder continues on the task context below
                    // instead of being routed through legacy txn ownership.
                    let rides_legacy = legacy_session_txn
                        .as_ref()
                        .and_then(|txn_id| self.txns.get(txn_id))
                        .is_some_and(|txn| txn.by() == holder);
                    if rides_legacy {
                        return self.resolve_txn(name, input.arguments, holder).map_err(
                            |(kind, message)| ScopeRefusal {
                                kind,
                                message,
                                data: None,
                                task_id: None,
                                plan_step: None,
                                counted: None,
                                carried: None,
                            },
                        );
                    }
                }
                if let Some(txn_id) = &explicit_legacy {
                    match self.txns.get(txn_id) {
                        Some(txn) => match txn.task() {
                            // The explicit legacy id is this task's own transaction: harmless,
                            // ride the task (the arg is stripped before the capability sees it).
                            Some(txn_task) if txn_task == inherited => Some(inherited.clone()),
                            Some(other) => {
                                return Err(ScopeRefusal::mismatch_other_task(
                                    name, other, inherited,
                                ))
                            }
                            // A plain legacy txn handed alongside a task-owned resource: if it
                            // names another session it is the legacy mismatch; otherwise the two
                            // contexts disagree.
                            // A plain legacy txn on a task-owned session: while the task is
                            // running and the caller effectively holds it, the legacy session
                            // transaction keeps working (the retained session/runs tests drive
                            // exact legacy txn ids on sessions created before their txn.begin).
                            // A task that ended/paused/handed over refuses first; the legacy
                            // resolution below then answers txn_unknown/txn_ended/txn mismatch.
                            None => {
                                if let Some(task) = self.txns.task(inherited) {
                                    if let Err(error) = check_task_owner(&task, holder) {
                                        let counted = matches!(error, TaskError::Paused { .. });
                                        return Err(ScopeRefusal::from_task(
                                            name, &task, error, input.meta, counted,
                                        ));
                                    }
                                }
                                None
                            }
                        },
                        None => None,
                    }
                } else {
                    Some(inherited.clone())
                }
            }
            (None, None) => {
                // A7 hard contract: on an enforced AI door any non-ambient call with no running
                // task is refused `task_required` before any side effect. Legacy transaction state
                // never stands in for a task, and no auto task is created. Ambient reads stay
                // task-free (they still need the identity headers, enforced in `call.rs`). An
                // explicit `txn` that names a task transaction still binds that task.
                if input.enforce_contract {
                    let explicit_txn_task = explicit_legacy.as_ref().and_then(|txn_id| {
                        self.txns.get(txn_id).and_then(|txn| txn.task().cloned())
                    });
                    if let Some(task) = explicit_txn_task {
                        Some(task)
                    } else {
                        let current = input.current.clone().and_then(|id| {
                            self.txns
                                .task(&id)
                                .filter(|task| !task.state.is_ended())
                                .map(|task| task.id)
                        });
                        match current {
                            Some(id) => {
                                from_current = true;
                                Some(id)
                            }
                            None => {
                                if !matches!(input.meta.plan_step, PlanStepMeta::Absent) {
                                    return Err(ScopeRefusal::no_plan_step(name));
                                }
                                if core_registry::ambient_read(name) {
                                    return Ok(TxnResolution {
                                        policy,
                                        session: session.clone(),
                                        candidate: None,
                                        counted: None,
                                        carried: None,
                                        explicit: false,
                                        task: None,
                                        plan_step: None,
                                        step_title: None,
                                        auto_task: false,
                                        supersede_auto: None,
                                    });
                                }
                                // Owner pause outranks the task hint: `task.begin` is paused too,
                                // so a paused client must stop and tell the owner rather than be
                                // told to begin a task it cannot begin.
                                if self.operator.control.is_operator_paused() {
                                    return Err(ScopeRefusal::operator_paused(name));
                                }
                                return Err(ScopeRefusal::task_required());
                            }
                        }
                    }
                } else if let Some(txn_id) = &explicit_legacy {
                    // An explicit `txn` that names a task transaction is a task context (task
                    // state, owner and pause rules apply); any other explicit/implicit legacy
                    // context keeps the pre-Task path.
                    self.txns.get(txn_id).and_then(|txn| txn.task().cloned())
                } else if legacy_tool || has_implicit_legacy || auto_task_excluded(holder) {
                    None
                } else {
                    let current = input.current.clone().and_then(|id| {
                        self.txns
                            .task(&id)
                            .filter(|task| !task.state.is_ended())
                            .map(|task| task.id)
                    });
                    match current {
                        Some(id) => {
                            from_current = true;
                            Some(id)
                        }
                        None => {
                            // A plan step belongs to an existing bound task: without one this
                            // is `plan_step_invalid`, and the call must not auto-create a fresh
                            // task per attempt. Auto creation itself is deferred until after
                            // authorization/audit preflight (see `call.rs`).
                            if !matches!(input.meta.plan_step, PlanStepMeta::Absent) {
                                return Err(ScopeRefusal::no_plan_step(name));
                            }
                            // A6: a bare call to the session-free read-only ambient set needs no
                            // task and must not leave a running auto task; it falls through to
                            // the legacy transaction resolution, which answers no task for an
                            // exempt read. Calls that need a task/session (and any ambient call
                            // made under a current task) keep the current behavior.
                            if core_registry::ambient_read(name) {
                                return Ok(TxnResolution {
                                    policy,
                                    session: session.clone(),
                                    candidate: None,
                                    counted: None,
                                    carried: None,
                                    explicit: false,
                                    task: None,
                                    plan_step: None,
                                    step_title: None,
                                    auto_task: false,
                                    supersede_auto: None,
                                });
                            }
                            return Ok(TxnResolution {
                                policy,
                                session: session.clone(),
                                candidate: None,
                                counted: None,
                                carried: None,
                                explicit: false,
                                task: None,
                                plan_step: None,
                                step_title: None,
                                auto_task: true,
                                supersede_auto: None,
                            });
                        }
                    }
                }
            }
        };

        let Some(task) = task_id.take() else {
            // Page/operator calls, `txn.*`, and calls with an explicit/session legacy transaction
            // keep the pre-Task resolution and refusal vocabulary.
            if !matches!(input.meta.plan_step, PlanStepMeta::Absent) {
                return Err(ScopeRefusal::no_plan_step(name));
            }
            return self
                .resolve_txn(name, input.arguments, holder)
                .map_err(|(kind, message)| ScopeRefusal {
                    kind,
                    message,
                    data: None,
                    task_id: None,
                    plan_step: None,
                    counted: None,
                    carried: None,
                });
        };

        // 6. Task-bound call: load, check state/ownership/pause, step, activity and binding.
        let Some(task) = self.txns.task(&task) else {
            return Err(ScopeRefusal {
                kind: "task_unknown",
                message: format!(
                    "{name}: task_unknown: no task with that id exists on this device; if the \
                     machine restarted, its live tasks were reset — begin a new one with \
                     `task.begin`"
                ),
                data: Some(json!({ "code": "task_unknown" })),
                task_id: Some(task),
                plan_step: None,
                counted: None,
                carried: None,
            });
        };
        if let Err(error) = check_task_owner(&task, holder) {
            // A paused-task refusal counts against the task (it is a decision about this task's
            // call); ended/handed-over refusals are about a finished or transferred task.
            let counted = matches!(error, TaskError::Paused { .. });
            return Err(ScopeRefusal::from_task(
                name, &task, error, input.meta, counted,
            ));
        }
        // A task may attribute at most MAX_TASK_SESSIONS sessions: refuse a call that creates a
        // terminal, browser page or run before the live object exists, rather than creating a
        // session that cannot be bound to its task. A bare AI call whose full task is the
        // holder-current automatic task instead rotates: the old task is retired once this call
        // has passed authorization/audit preflight, and the call runs in a fresh automatic task.
        // An explicit `_meta.task`, a named session's task, a paused/handed-over task and a task
        // with another call in flight keep the refusal below.
        if matches!(name, "terminal.create" | "browser.open" | "runs.exec")
            && task.sessions.len() >= MAX_TASK_SESSIONS
        {
            if from_current
                && task.origin == TaskOrigin::Auto
                && task.state == TaskState::Running
                && matches!(input.meta.plan_step, PlanStepMeta::Absent)
                && task.in_flight == 0
            {
                return Ok(TxnResolution {
                    policy,
                    session: session.clone(),
                    candidate: None,
                    counted: None,
                    carried: None,
                    explicit: false,
                    task: None,
                    plan_step: None,
                    step_title: None,
                    auto_task: true,
                    supersede_auto: Some(task.id.clone()),
                });
            }
            return Err(ScopeRefusal::from_task(
                name,
                &task,
                TaskError::TooManySessions {
                    max: MAX_TASK_SESSIONS,
                },
                input.meta,
                true,
            ));
        }
        let (plan_step, step_title) = match input.meta.plan_step {
            PlanStepMeta::Absent => (None, None),
            PlanStepMeta::Invalid => {
                return Err(ScopeRefusal::plan_step_invalid(
                    name,
                    &task,
                    task.plan_steps(),
                ))
            }
            PlanStepMeta::Step(step) => {
                let Some(plan) = &task.plan else {
                    return Err(ScopeRefusal::plan_step_invalid(name, &task, 0));
                };
                let Some(entry) = plan.get(step) else {
                    return Err(ScopeRefusal::plan_step_invalid(name, &task, plan.len()));
                };
                (Some(step), Some(entry.title.clone()))
            }
        };
        // Attach an unbound session of the caller's own holder on its first task-bound call; a
        // session created under this task was bound at create time. Foreign sessions were refused
        // above / by the legacy ownership rule.
        if inherited_task.is_none() {
            if let Some(session_ref) = &session {
                if let Some(session_id) = &terminal_session_id {
                    if self.terminal.holder_of(session_id).as_ref() == Some(holder)
                        && !task.state.is_ended()
                    {
                        let _ = self.txns.attach_session(
                            &task.id,
                            session_ref,
                            "terminal",
                            name,
                            holder,
                            now,
                        );
                    }
                }
            }
        }
        let Some(task) = self.txns.touch_task_step(&task.id, plan_step, now) else {
            return Err(ScopeRefusal::from_task(
                name,
                &task,
                TaskError::Unknown,
                input.meta,
                false,
            ));
        };
        // Reconnecting to a detached task clears the flag on the first live call that resumes it.
        // A call already cancelled because its session closed must not reattach the task as it
        // unwinds: the disconnect hook owns the detached state.
        if task.ai_detached
            && task.effective_holder() == holder
            && !is_operator(holder)
            && input.control.reason().is_none()
        {
            if let Some(updated) = self.txns.mark_task_attached(&task.id, now) {
                let _ = publish_task_event(
                    self.bus.as_deref(),
                    "task.attached",
                    input.subject,
                    Some(input.trace),
                    updated.event_facts(Some(input.trace)),
                );
            }
        }
        if input.meta.task.is_none() && inherited_task.is_none() {
            // The task came from the connection/holder current slot or was auto-created.
            if let Some(current) = &input.current {
                if current == &task.id {
                    // already bound
                } else {
                    bind_current(input.session_handle, holder, &task.id, &self.txns);
                }
            } else {
                bind_current(input.session_handle, holder, &task.id, &self.txns);
            }
        }
        let carried = Some(task.txn.clone());
        Ok(TxnResolution {
            policy,
            session,
            candidate: carried.clone(),
            counted: carried.clone(),
            carried,
            explicit: false,
            task: Some(task),
            plan_step,
            step_title,
            auto_task: false,
            supersede_auto: None,
        })
    }

    /// Begin an ad-hoc `origin=auto` task for a bare AI call and publish any capacity evictions
    /// it caused. The new task's `task.started` is published only once the call has passed
    /// authorization and its audit begin line is on disk (and never on rollback), so a refused
    /// or malformed call leaves no ghost task or task event.
    ///
    /// When `supersede` names the full automatic task this call resolved from, that task is
    /// retired here (after the call's authorization, schema, audit preflight and approval gate
    /// passed) with its `task.expired` audit row and event, before the fresh task begins.
    pub(super) async fn begin_auto_task(
        &self,
        input: &ScopeInput<'_>,
        now: i64,
        supersede: Option<&TaskId>,
    ) -> Result<Task, ScopeRefusal> {
        let name = input.name;
        if let Some(old_id) = supersede {
            let reason = format!(
                "the automatic task reached its {MAX_TASK_SESSIONS}-session limit; the next \
                 call continues in a new automatic task"
            );
            if let Some(retired) =
                self.txns
                    .retire_full_auto_task(old_id, input.holder, &reason, now)
            {
                let trace = record_task_expiry(&self.audit, &retired, &reason, now).await;
                // An ended task closes its open browser pages (terminals and runs stay for the
                // operator); the next task gets fresh browser capacity instead of inheriting
                // dangling pages bound to an expired task.
                let _ = self
                    .close_task_browser_sessions(
                        &retired.id,
                        input.holder,
                        false,
                        None,
                        Some(&trace),
                        "task.expired",
                    )
                    .await;
                let _ = publish_task_event(
                    self.bus.as_deref(),
                    "task.expired",
                    None,
                    Some(&trace),
                    retired.ended_event(Some(&reason), Some(&trace)),
                );
            }
        }
        let title = auto_task_title(name, input.arguments);
        match self.txns.begin_task(
            input.holder,
            &title,
            None,
            None,
            TaskOrigin::Auto,
            input.client,
            None,
            now,
        ) {
            Ok(begin) => {
                for evicted in &begin.evicted {
                    let trace =
                        record_task_expiry(&self.audit, evicted, TASK_CAPACITY_REASON, now).await;
                    let _ = publish_task_event(
                        self.bus.as_deref(),
                        "task.expired",
                        None,
                        Some(&trace),
                        evicted.ended_event(Some(TASK_CAPACITY_REASON), Some(&trace)),
                    );
                }
                Ok(begin.task)
            }
            Err(error) => Err(ScopeRefusal {
                kind: error.code(),
                message: error.message(name),
                data: Some(error.data()),
                task_id: None,
                plan_step: None,
                counted: None,
                carried: None,
            }),
        }
    }

    /// Finish adopting a just-created auto task: attach the caller's own named session on its
    /// first task-bound call (when it has one), renew the task's activity clock, and bind the
    /// task as the connection's / holder's current task.
    pub(super) fn adopt_auto_task(&self, input: &ScopeInput<'_>, task: Task) -> Task {
        if let Some(session_ref) = named_session(input.name, input.arguments) {
            if let Some(session_id) = SessionId::parse(session_ref.as_str()) {
                if self.terminal.holder_of(&session_id).as_ref() == Some(input.holder)
                    && !task.state.is_ended()
                {
                    let _ = self.txns.attach_session(
                        &task.id,
                        &session_ref,
                        "terminal",
                        input.name,
                        input.holder,
                        crate::http::now_ms(),
                    );
                }
            }
        }
        let task = self
            .txns
            .touch_task_step(&task.id, None, crate::http::now_ms())
            .unwrap_or(task);
        bind_current(input.session_handle, input.holder, &task.id, &self.txns);
        task
    }
}

fn empty_resolution(policy: TxnPolicy, session: Option<SessionRef>) -> TxnResolution {
    TxnResolution {
        policy,
        session,
        candidate: None,
        counted: None,
        carried: None,
        explicit: false,
        task: None,
        plan_step: None,
        step_title: None,
        auto_task: false,
        supersede_auto: None,
    }
}

/// One task-bound call's in-flight mark: capacity eviction skips a task with a call running, and
/// the mark is cleared on every exit path by `Drop`.
pub(super) struct TaskCallGuard {
    txns: std::sync::Arc<crate::txns::TxnRegistry>,
    txn: TxnId,
}

impl TaskCallGuard {
    pub(super) fn new(
        txns: &std::sync::Arc<crate::txns::TxnRegistry>,
        txn: &TxnId,
    ) -> TaskCallGuard {
        txns.task_call_started(txn);
        TaskCallGuard {
            txns: std::sync::Arc::clone(txns),
            txn: txn.clone(),
        }
    }
}

impl Drop for TaskCallGuard {
    fn drop(&mut self) {
        self.txns.task_call_finished(&self.txn);
    }
}

/// The browser-target attribution hook: browser targets are not task-attributed yet (follow-up
/// lane), so no inherited task is returned here. The signature is the typed seam: when the
/// browser registry records an owning task, this returns it.
#[allow(dead_code)]
pub(super) fn task_of_browser_target(_target: &str) -> Option<TaskId> {
    // TODO(browser-attribution): read the target's owning task from BrowserRegistry.
    None
}

/// The run attribution hook: runs are not task-attributed yet (follow-up lane); same seam as
/// [`task_of_browser_target`].
#[allow(dead_code)]
pub(super) fn task_of_run(_run_id: &str) -> Option<TaskId> {
    // TODO(run-attribution): read the run's owning task from Runs.
    None
}
