//! The transaction lifecycle: the idle reaper, owner-abort auditing, and the gate's resolution.
//!
//! Extracted from `mcp.rs` (seam groups G08, G09 and G16). `close_browser_session_on_end` and
//! `record_owner_abort` stay `pub(crate)` (other modules call them through `crate::mcp`), while
//! `spawn_txn_reaper`/`resolve_txn`/`admit_txn` widen to `pub(super)` for the parent service and
//! the sibling dispatch module.

use std::sync::Arc;

use serde_json::{Map, Value};
use summrise_core::registry as core_registry;
use summrise_core::{may_operate_session, Holder, SessionRef, TxnId, TxnPolicy, WORKING_TXN_ARG};

use crate::capabilities::browser;
use crate::capabilities::terminal::SessionId;
use crate::txns::{Receipt, TaskExpiry, TxnRegistry, TASK_REAP_INTERVAL_MS, TXN_IDLE_TIMEOUT_MS};

use super::{
    publish_task_event, record_task_expiry, session_required, Arrival, Audit, DeviceServer,
    TxnResolution, TXN_IDLE_REASON,
};

/// Whether a tool's named session is ownership-checked before transaction resolution (O9).
///
/// Every tool that operates on a live session is: `terminal.read`/`write`/`resize`/`close`/
/// `screen` and `txn.begin {session}`. `terminal.goal` keeps its own writer rule
/// (`not_goal_writer`, so the existing goal tests and the Owner-door claim stay unchanged); a
/// foreign goal write is refused by `may_write_goal`, never silently allowed.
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

/// Whether a call may run for the owner without a working transaction (O9).
///
/// `terminal.close` and the diagnostic reads (`terminal.read`, `terminal.screen`) work for the
/// session's owner without forcing a new transaction; side-effecting writes and resizes still
/// require one. An explicit ended/unknown/mismatched transaction is still refused through the
/// normal gate (the exemption only applies when nothing was explicitly named and no session
/// transaction is working).
fn owner_diagnostic(name: &str) -> bool {
    matches!(name, "terminal.read" | "terminal.screen" | "terminal.close")
}

/// The refusal for a session another holder owns (O9): distinct from `txn_required`.
fn session_not_owned(name: &str, session: &str) -> (&'static str, String) {
    (
        "session_not_owned",
        format!(
            "{name}: session_not_owned: session {session} belongs to another holder; only the \
             caller that opened it may read, write, resize, close or screen it — open your own \
             session with `terminal.create` and use that id"
        ),
    )
}

/// Start the device's idle-transaction reaper.
///
/// The task holds only a weak reference to the registry, so dropping the service and its returned
/// registry ends the loop at the next tick. Audit I/O happens after the registry lock is released.
pub(super) fn spawn_txn_reaper(
    txns: Arc<TxnRegistry>,
    audit: Arc<Audit>,
    browser: Arc<browser::BrowserRegistry>,
    bus: Option<Arc<summrise_bus::Bus>>,
) {
    let Ok(handle) = tokio::runtime::Handle::try_current() else {
        eprintln!(
            "summrise-device: no Tokio runtime; the transaction idle reaper is not running in this process"
        );
        return;
    };
    let weak = Arc::downgrade(&txns);
    handle.spawn(async move {
        // One 5-minute sweep covers both legs: legacy transactions keep their 24-hour cutoff and
        // tasks expire on their per-task idle bound (default 30 minutes), so expiry happens
        // within the bound plus at most one tick.
        let mut ticker =
            tokio::time::interval(std::time::Duration::from_millis(TASK_REAP_INTERVAL_MS));
        ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        loop {
            ticker.tick().await;
            let Some(txns) = weak.upgrade() else {
                break;
            };
            reap_idle(
                &txns,
                &audit,
                browser.as_ref(),
                bus.as_deref(),
                crate::http::now_ms(),
            )
            .await;
        }
    });
}

/// Close a work session's broker contexts at the moment its session or transaction ends.
///
/// One helper for `txn.commit`/`txn.abort`, the idle reaper and terminal-session close, so no cleanup
/// waits for a later `browser.*` call. Device-scope work has no session owner, and `off`/`shadow`
/// modes have no broker contexts; both are harmless no-ops.
pub(crate) async fn close_browser_session_on_end(
    browser: &browser::BrowserRegistry,
    session: Option<&str>,
) {
    if let Some(session) = session {
        browser.close_broker_session(session).await;
    }
}

/// One deterministic reaper pass: end idle records first, then best-effort audit each owner abort.
pub(super) async fn reap_idle(
    txns: &TxnRegistry,
    audit: &Audit,
    browser: &browser::BrowserRegistry,
    bus: Option<&summrise_bus::Bus>,
    now_ms: i64,
) {
    let cutoff_ms = now_ms.saturating_sub(TXN_IDLE_TIMEOUT_MS);
    let receipts = txns.expire_idle(cutoff_ms, now_ms, TXN_IDLE_REASON);
    for receipt in receipts {
        close_browser_session_on_end(browser, receipt.session.as_ref().map(SessionRef::as_str))
            .await;
        record_owner_abort(audit, &receipt, TXN_IDLE_REASON, now_ms).await;
    }
    // Task idle expiry (D9): the last-resort cleanup. The task and its working transaction end
    // together inside the registry; the audit pair and `task.expired` event are written here,
    // after the lock is released.
    let expired: Vec<TaskExpiry> = txns.expire_idle_tasks(now_ms);
    for expiry in expired {
        let trace = record_task_expiry(audit, &expiry.task, &expiry.reason, now_ms).await;
        let _ = publish_task_event(
            bus,
            "task.expired",
            None,
            Some(&trace),
            expiry.task.ended_event(Some(&expiry.reason), Some(&trace)),
        );
    }
}

/// Write the synthetic panel-owner `txn.abort` pair for an automatic cleanup.
///
/// Cleanup has already changed the registry. A missing authorization row is logged and returns;
/// neither it nor a failed end row can leave the transaction working or stop later receipts.
pub(crate) async fn record_owner_abort(audit: &Audit, receipt: &Receipt, reason: &str, at_ms: i64) {
    let id = audit.next_id();
    let args = format!("reason={reason}");
    if !audit
        .begin(
            id,
            at_ms,
            "txn.abort",
            "allow",
            Arrival::Panel,
            None,
            None,
            Some(&args),
            Some(receipt.txn.as_str()),
            false,
        )
        .await
    {
        eprintln!(
            "summrise-device: could not audit owner abort for {}: the authorization line was not written",
            receipt.txn.as_str()
        );
        return;
    }
    audit
        .end(
            id,
            at_ms,
            true,
            None,
            Arrival::Panel,
            None,
            None,
            Some(crate::txns::state_name(receipt.state)),
            None,
            Some(receipt.txn.as_str()),
        )
        .await;
}

impl DeviceServer {
    /// The transaction a call would ride, resolved before `authorize` decides anything.
    ///
    /// This is a lookup, not a gate: `policy != Required` answers no transaction (except that
    /// `txn.commit`/`txn.abort` carry the record they name), and a Required call answers the
    /// explicit `txn` if it has one, else the named session's working transaction, else the
    /// caller's working device-scope transaction. Whether that candidate is usable is
    /// [`DeviceServer::admit_txn`]'s question.
    pub(super) fn resolve_txn(
        &self,
        name: &str,
        arguments: &Map<String, Value>,
        holder: &Holder,
    ) -> Result<TxnResolution, (&'static str, String)> {
        let policy = core_registry::txn_policy(name).unwrap_or(TxnPolicy::Required);
        let session = core_registry::session_arg(name)
            .and_then(|argument| arguments.get(argument))
            .and_then(Value::as_str)
            .map(SessionRef::new);
        // O9: a foreign session is refused BEFORE any transaction is resolved, so the answer is
        // `session_not_owned` (a distinct, actionable refusal) rather than `txn_required` or
        // `session_required`. An unknown id is not foreign: it keeps the normal gate/capability
        // answers (`unknown_session` / `txn_required` / `session_required`).
        if ownership_checked(name) {
            if let Some(session) = &session {
                if let Some(id) = SessionId::parse(session.as_str()) {
                    if let Some(owner) = self.terminal.holder_of(&id) {
                        if !may_operate_session(&owner, holder) {
                            return Err(session_not_owned(name, session.as_str()));
                        }
                    }
                }
            }
        }
        if policy != TxnPolicy::Required {
            // `txn.commit`/`txn.abort` name the record they end; the row is grouped under it even
            // though the call itself needs no transaction (or it could not end the one it ends).
            let carried = match name {
                "txn.commit" | "txn.abort" => arguments
                    .get(WORKING_TXN_ARG)
                    .and_then(Value::as_str)
                    .map(TxnId::new),
                _ => None,
            };
            return Ok(TxnResolution {
                policy,
                session,
                candidate: None,
                counted: None,
                carried,
                explicit: false,
                task: None,
                plan_step: None,
                step_title: None,
                auto_task: false,
                supersede_auto: None,
            });
        }
        let explicit = match arguments.get(WORKING_TXN_ARG) {
            None | Some(Value::Null) => None,
            Some(Value::String(txn)) if !txn.is_empty() => Some(TxnId::new(txn)),
            Some(_) => {
                return Err((
                    "txn_unknown",
                    format!(
                        "{name}: txn_unknown: the `txn` argument must be a transaction id string"
                    ),
                ))
            }
        };
        let explicit_arg = explicit.is_some();
        let candidate = match explicit {
            Some(txn) => Some(txn),
            None => match &session {
                Some(session) => self
                    .txns
                    .working_on(session)
                    .or_else(|| self.txns.working_device_scope(holder)),
                None => self.txns.working_device_scope(holder),
            },
        };
        Ok(TxnResolution {
            policy,
            session,
            candidate: candidate.clone(),
            counted: candidate.clone(),
            carried: candidate,
            explicit: explicit_arg,
            task: None,
            plan_step: None,
            step_title: None,
            auto_task: false,
            supersede_auto: None,
        })
    }

    /// The policy gate: is the resolved candidate a working transaction of the right scope?
    ///
    /// A missing transaction is `txn_required` with the sentence that says how to fix it; an id
    /// the device does not hold is `txn_unknown`; an ended one `txn_ended`; a transaction of
    /// another session `txn_session_mismatch`; a device-scope one naming a session (or the reverse)
    /// `txn_scope_mismatch`.
    ///
    /// **A CLIENT CREDENTIAL MUST WORK INSIDE A SESSION (round 27).** For a token, a grant or a
    /// mesh peer a missing transaction is `session_required` rather than `txn_required`, and a
    /// device-scope transaction is refused even though the record exists and is working: only the
    /// console's operator, the panel and the install door may begin one. The other direction is the
    /// lawful path, so a session-bound transaction **is** admitted for a tool that names no session
    /// (`files.*`, `plugins.*`) — the session is the umbrella, and the tool need not name it.
    pub(super) fn admit_txn(
        &self,
        name: &str,
        resolution: &TxnResolution,
        holder: &Holder,
    ) -> Result<Option<TxnId>, (&'static str, String)> {
        if resolution.policy != TxnPolicy::Required {
            return Ok(None);
        }
        let client = holder.kind.is_client_credential();
        // O9: `terminal.close` and the diagnostic reads (`terminal.read`, `terminal.screen`) work
        // for the session's owner without forcing a new transaction. The exemption is only for
        // an inherited/absent transaction: an explicit ended, unknown or mismatched `txn` still
        // goes through the normal gate and keeps its `txn_ended`/`txn_unknown`/`txn_*` answer.
        if owner_diagnostic(name) {
            if let Some(session) = &resolution.session {
                if let Some(id) = SessionId::parse(session.as_str()) {
                    if let Some(owner) = self.terminal.holder_of(&id) {
                        if may_operate_session(&owner, holder) {
                            let exempt = match &resolution.candidate {
                                None => true,
                                Some(id) => {
                                    !resolution.explicit
                                        && self
                                            .txns
                                            .get(id)
                                            .is_some_and(|txn| txn.is_device_scope())
                                }
                            };
                            if exempt {
                                return Ok(None);
                            }
                        }
                    }
                }
            }
        }
        let Some(id) = &resolution.candidate else {
            if client {
                return Err(("session_required", session_required(name)));
            }
            return Err((
                "txn_required",
                format!(
                    "{name}: txn_required: this machine call needs a working transaction: \
                     `txn.begin {{session, purpose}}` for work on a session, `txn.begin {{purpose}}` \
                     for work on the machine, then run the call or pass `txn`"
                ),
            ));
        };
        let Some(txn) = self.txns.get(id) else {
            return Err((
                "txn_unknown",
                format!(
                    "{name}: txn_unknown: no transaction with that id is open on this device; if \
                     the machine restarted, its transactions were reset — begin a new transaction \
                     (create a new terminal session first if you need one)"
                ),
            ));
        };
        if !txn.is_working() {
            return Err((
                "txn_ended",
                format!(
                    "{name}: txn_ended: that transaction has ended; begin a new one with \
                     `txn.begin {{session, purpose}}` (or `txn.begin {{purpose}}` on the machine)"
                ),
            ));
        }
        if client && txn.is_device_scope() {
            // A working device-scope record is still not this caller's to ride: the refusal names
            // the session the work belongs in, not the id it passed.
            return Err(("session_required", session_required(name)));
        }
        // O9: only the holder that began a transaction may ride it. A client/remote holder cannot
        // pass another holder's session-bound transaction as the umbrella for a session-less call;
        // the machine's own Owner doors keep their legacy access (`may_end`/`may_write_goal`).
        if txn.by() != holder {
            return Err((
                "txn_not_author",
                format!(
                    "{name}: txn_not_author: that transaction belongs to another holder; pass the \
                     `txn` id your own `txn.begin` returned, or begin your own with \
                     `txn.begin {{session, purpose}}`"
                ),
            ));
        }
        match txn.admits(resolution.session.as_ref()) {
            Ok(()) => Ok(Some(id.clone())),
            // A client's session-bound transaction is the umbrella for a tool that names no
            // session. The install door keeps its existing machine-call scope rule, except that
            // `browser.open` explicitly adopts the carried Session as the new tab's owner.
            Err(summrise_core::TxnError::ScopeMismatch)
                if (client || name == "browser.open")
                    && resolution.session.is_none()
                    && !txn.is_device_scope() =>
            {
                Ok(Some(id.clone()))
            }
            Err(summrise_core::TxnError::SessionMismatch) => Err((
                "txn_session_mismatch",
                format!(
                    "{name}: txn_session_mismatch: that transaction belongs to another session; \
                     pass the transaction of the session this call names, or begin one with \
                     `txn.begin {{session, purpose}}`"
                ),
            )),
            Err(summrise_core::TxnError::ScopeMismatch) => Err((
                "txn_scope_mismatch",
                format!(
                    "{name}: txn_scope_mismatch: a session-bound call needs a session-bound \
                     transaction, and a machine call needs a device-scope one"
                ),
            )),
            Err(other) => Err((
                "txn_scope_mismatch",
                format!("{name}: txn_scope_mismatch: {other}"),
            )),
        }
    }
}
