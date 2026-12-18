//! The transaction lifecycle: the idle reaper, owner-abort auditing, and the gate's resolution.
//!
//! Extracted from `mcp.rs` (seam groups G08, G09 and G16). `close_browser_session_on_end` and
//! `record_owner_abort` stay `pub(crate)` (other modules call them through `crate::mcp`), while
//! `spawn_txn_reaper`/`resolve_txn`/`admit_txn` widen to `pub(super)` for the parent service and
//! the sibling dispatch module.

use std::sync::Arc;

use serde_json::{Map, Value};
use summrise_core::registry as core_registry;
use summrise_core::{Holder, SessionRef, TxnId, TxnPolicy, WORKING_TXN_ARG};

use crate::capabilities::browser;
use crate::txns::{Receipt, TxnRegistry, TXN_IDLE_TIMEOUT_MS, TXN_REAP_INTERVAL_MS};

use super::{session_required, Arrival, Audit, DeviceServer, TxnResolution, TXN_IDLE_REASON};

/// Start the device's idle-transaction reaper.
///
/// The task holds only a weak reference to the registry, so dropping the service and its returned
/// registry ends the loop at the next tick. Audit I/O happens after the registry lock is released.
pub(super) fn spawn_txn_reaper(
    txns: Arc<TxnRegistry>,
    audit: Arc<Audit>,
    browser: Arc<browser::BrowserRegistry>,
) {
    let Ok(handle) = tokio::runtime::Handle::try_current() else {
        eprintln!(
            "summrise-device: no Tokio runtime; the transaction idle reaper is not running in this process"
        );
        return;
    };
    let weak = Arc::downgrade(&txns);
    handle.spawn(async move {
        let mut ticker =
            tokio::time::interval(std::time::Duration::from_millis(TXN_REAP_INTERVAL_MS));
        ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        loop {
            ticker.tick().await;
            let Some(txns) = weak.upgrade() else {
                break;
            };
            reap_idle(&txns, &audit, browser.as_ref(), crate::http::now_ms()).await;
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
    now_ms: i64,
) {
    let cutoff_ms = now_ms.saturating_sub(TXN_IDLE_TIMEOUT_MS);
    let receipts = txns.expire_idle(cutoff_ms, now_ms, TXN_IDLE_REASON);
    for receipt in receipts {
        close_browser_session_on_end(browser, receipt.session.as_ref().map(SessionRef::as_str))
            .await;
        record_owner_abort(audit, &receipt, TXN_IDLE_REASON, now_ms).await;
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
                format!("{name}: txn_ended: that transaction has ended; begin a new one"),
            ));
        }
        if client && txn.is_device_scope() {
            // A working device-scope record is still not this caller's to ride: the refusal names
            // the session the work belongs in, not the id it passed.
            return Err(("session_required", session_required(name)));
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
                    "{name}: txn_session_mismatch: that transaction belongs to another session"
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
