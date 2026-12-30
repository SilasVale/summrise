//! The audit event log: the append-only `events.jsonl` and the `begin`/`end` line shapes.
//!
//! Extracted from `mcp.rs` (seam group G27). [`Audit`] is the sink every door writes through
//! (`crate::mcp::Audit` is re-exported by the parent, so no caller path changes); the two line
//! structs are private to this module because only the methods below build them.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;

use serde::Serialize;
use serde_json::Value;
use summrise_core::TxnId;
use tokio::io::AsyncWriteExt;

use super::{audit_tool, Arrival, DeviceServer};

/// The largest the audit file may become before it is rotated to `events.1.jsonl`.
const AUDIT_MAX_BYTES: u64 = 64 * 1024 * 1024;

/// Publish one task lifecycle event (`task.started`, `task.updated`, `task.ended`,
/// `task.expired`, `task.detached`, `task.attached`, `task.session`) to the process journal.
///
/// The caller owns the payload's closed fields; the trace names the call that caused the fact so
/// an operator can join the audit pair and the event, and `subject` is the same door attribution
/// the call events carry.
pub(crate) fn publish_task_event(
    bus: Option<&summrise_bus::Bus>,
    kind: &str,
    subject: Option<&Value>,
    trace: Option<&str>,
    payload: Value,
) -> Option<u64> {
    let bus = bus?;
    let envelope = bus
        .publish_traced(
            summrise_bus::Plane::Control,
            kind,
            subject.cloned(),
            trace,
            payload,
        )
        .ok()?;
    Some(envelope.seq)
}

/// Write the audit pair and `task.expired` event for a task the idle reaper or capacity pressure
/// ended: the synthetic `task.expired` row is the durable trace of why the task ended, with the
/// same task id, holder, client and transaction the live rows carry.
pub(crate) async fn record_task_expiry(
    audit: &Audit,
    task: &crate::txns::Task,
    reason: &str,
    at_ms: i64,
) -> String {
    let id = audit.next_id();
    let args = format!("reason={reason}");
    let trace = format!("task-expired-{}", task.id.as_str());
    let task_id = task.id.as_str();
    let holder_id = task.effective_holder().identity();
    let holder_kind = task.effective_holder().kind.as_str();
    let client_name = task.client.as_ref().map(|client| client.name.as_str());
    let client_version = task
        .client
        .as_ref()
        .and_then(|client| client.version.as_deref());
    // Attribution comes from the task's own effective holder, never from whichever caller
    // happened to trigger the sweep/capacity pressure: a fleet-token or page task's expiry row
    // keeps that holder's scope, caller and credential facts.
    let holder = task.effective_holder();
    let group = holder.kind == summrise_core::HolderKind::Page
        || (holder.kind == summrise_core::HolderKind::Token && holder.caller_device_id().is_some());
    let scope = if group { "group" } else { "local" };
    let arrival = if group {
        Arrival::Mesh
    } else {
        Arrival::Loopback
    };
    let caller_device_id = holder.caller_device_id().map(str::to_owned);
    let (credential_kind, credential_id) = match holder.kind {
        summrise_core::HolderKind::Page => ("page_grant", holder.identity()),
        summrise_core::HolderKind::Token if caller_device_id.is_some() => (
            "fleet_token",
            holder
                .token_record_id()
                .map(str::to_owned)
                .unwrap_or_else(|| holder.identity()),
        ),
        summrise_core::HolderKind::Token => (
            "token",
            holder.token_id.clone().unwrap_or_else(|| holder.identity()),
        ),
        summrise_core::HolderKind::Install => ("install_token", "install".to_owned()),
        summrise_core::HolderKind::Panel => ("local_page", "panel".to_owned()),
        summrise_core::HolderKind::Console => (
            "console_operator",
            holder
                .token_id
                .clone()
                .unwrap_or_else(|| "operator".to_owned()),
        ),
        summrise_core::HolderKind::Grant => ("console_grant", holder.identity()),
        summrise_core::HolderKind::Mesh => ("mesh_grant", holder.identity()),
    };
    let legacy_token_id = if holder.kind == summrise_core::HolderKind::Token {
        holder.token_record_id().map(str::to_owned)
    } else {
        None
    };
    let identity = AuditIdentity {
        tool: Some("task.expired"),
        call: Some(&trace),
        holder_kind: Some(holder_kind),
        holder_id: Some(&holder_id),
        credential_kind: Some(credential_kind),
        credential_id: Some(&credential_id),
        session: None,
        scope: Some(scope),
        task_id: Some(task_id),
        plan_step: None,
        client_id: None,
        client_name,
        client_version,
        caller_device_id: caller_device_id.as_deref(),
        loop_id: None,
        started_by: None,
    };
    audit
        .begin_enriched(
            id,
            at_ms,
            "task.expired",
            "allow",
            arrival,
            None,
            legacy_token_id.as_deref(),
            Some(&args),
            Some(task.txn.as_str()),
            Some(&trace),
            false,
            &identity,
        )
        .await;
    audit
        .end_enriched(
            id,
            at_ms,
            true,
            None,
            arrival,
            None,
            legacy_token_id.as_deref(),
            Some(task.state.as_str()),
            None,
            Some(task.txn.as_str()),
            &identity,
            Some(task.duration_ms()),
            Some("ok"),
        )
        .await;
    trace
}

/// Additive O9 facts on one audit row: the stable holder, caller, credential, session, scope and
/// trace join key. Every field is an id or a closed kind (never a secret, never a payload).
///
/// The same facts are written on the `begin` and `end` halves so either row answers "who called,
/// under which credential, on which session, in which scope"; `call` is the trace the group-scope
/// audit row joins on. Legacy rows built by [`Audit::begin`] / [`Audit::end`] carry none of these
/// (all `skip_serializing_if = None`), so their JSON is byte-for-byte what it always was.
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct AuditIdentity<'a> {
    /// The tool name (the `begin` row already carries it; the `end` row gains it).
    pub(crate) tool: Option<&'a str>,
    /// The per-call trace (`trace.call`), written on both halves so a reader joins them and the
    /// group-scope audit row without guessing.
    pub(crate) call: Option<&'a str>,
    pub(crate) holder_kind: Option<&'static str>,
    pub(crate) holder_id: Option<&'a str>,
    pub(crate) caller_device_id: Option<&'a str>,
    pub(crate) credential_kind: Option<&'static str>,
    pub(crate) credential_id: Option<&'a str>,
    pub(crate) session: Option<&'a str>,
    /// `"local"` (page/local MCP) or `"group"` (group MCP served/forwarded).
    pub(crate) scope: Option<&'static str>,
    /// The task the call is bound to, when it has one.
    pub(crate) task_id: Option<&'a str>,
    /// The plan step index the call named (`_meta.summrise.plan_step`), when valid.
    pub(crate) plan_step: Option<usize>,
    /// The stable client id captured from the verified `X-Summrise-Client-Id` hint, when one was
    /// sent (additive; omitted from JSON when absent).
    pub(crate) client_id: Option<&'a str>,
    /// The AI client's self-reported name/version (bounded attribution, never identity).
    pub(crate) client_name: Option<&'a str>,
    pub(crate) client_version: Option<&'a str>,
    /// The repro loop an action row (or a `loops.*` call) belongs to, when any.
    pub(crate) loop_id: Option<&'a str>,
    /// The holder identity that started the loop, when any.
    pub(crate) started_by: Option<&'a str>,
}

/// One `begin` line: the authorization decision was made and the capability is about to run.
#[derive(Serialize)]
struct AuditBegin<'a> {
    id: u64,
    ts_ms: i64,
    event: &'static str,
    tool: &'a str,
    decision: &'a str,
    transport: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    peer: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    token_id: Option<&'a str>,
    /// A redacted, length-capped summary of what the call asked for (the command for `runs.exec`).
    /// Never a credential: `summarize_args` scrubs by key name and by value shape before this field
    /// is built, and the journal is a file an operator reads, not a place to keep secrets.
    #[serde(skip_serializing_if = "Option::is_none")]
    args: Option<&'a str>,
    /// The transaction this call rides; absent when it rides none. A reader groups on this field,
    /// never on an argument.
    #[serde(skip_serializing_if = "Option::is_none")]
    txn: Option<&'a str>,
    /// The wire alias of `trace.call`: the per-call join key shared by this begin and its end.
    /// Additive only — omitted entirely when the caller minted none, so every legacy reader sees
    /// the exact line it saw before this field existed.
    #[serde(skip_serializing_if = "Option::is_none")]
    call: Option<&'a str>,
    /// `Some(true)` on the one call that makes a transaction possible (`terminal.create`; a browser
    /// page is not a session a transaction binds to, so `browser.open` is `Required`), so a reader
    /// can tell an exemption from a missing id.
    #[serde(skip_serializing_if = "Option::is_none")]
    bootstrap: Option<bool>,
    /// The closed reason a call was refused before dispatch; absent on every row that ran.
    #[serde(skip_serializing_if = "Option::is_none")]
    refused: Option<&'a str>,
    /// O9 additive identity facts; absent on legacy rows.
    #[serde(skip_serializing_if = "Option::is_none")]
    holder_kind: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    holder_id: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    caller_device_id: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    credential_kind: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    credential_id: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    session: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    scope: Option<&'a str>,
    /// Additive task binding: the task id, the plan step index and the AI client attribution.
    #[serde(skip_serializing_if = "Option::is_none")]
    task_id: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    plan_step: Option<usize>,
    #[serde(skip_serializing_if = "Option::is_none")]
    client_id: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    client_name: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    client_version: Option<&'a str>,
    /// The repro loop this row belongs to; additive.
    #[serde(skip_serializing_if = "Option::is_none")]
    loop_id: Option<&'a str>,
    /// The holder identity that started the loop; additive.
    #[serde(skip_serializing_if = "Option::is_none")]
    started_by: Option<&'a str>,
}

/// One `end` line: the call returned. `error_kind` is a closed set of names, never a message and
/// never an argument value.
#[derive(Serialize)]
struct AuditEnd<'a> {
    id: u64,
    ts_ms: i64,
    event: &'static str,
    ok: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    error_kind: Option<&'a str>,
    transport: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    peer: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    token_id: Option<&'a str>,
    /// The outcome in one line: an exit code, a state, or the first words of the answer. Capped by
    /// `summarize_outcome`, so a chatty tool cannot turn the audit into its own log.
    #[serde(skip_serializing_if = "Option::is_none")]
    outcome: Option<&'a str>,
    /// The run `runs.exec` produced. An id is not a value: it lets the transcript's expand read the
    /// full command line and the exit facts from the runs history while the audit still holds no
    /// argument values.
    #[serde(skip_serializing_if = "Option::is_none")]
    run_id: Option<&'a str>,
    /// The transaction this call rode, when it rode one. Spelled on the `end` line too, so a
    /// reader never has to pair the halves to learn it.
    #[serde(skip_serializing_if = "Option::is_none")]
    txn: Option<&'a str>,
    /// O9 additive facts for one end row: tool, trace join key, holder/caller, credential,
    /// session, duration and the closed result word. All absent on legacy rows.
    #[serde(skip_serializing_if = "Option::is_none")]
    tool: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    call: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    holder_kind: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    holder_id: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    caller_device_id: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    credential_kind: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    credential_id: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    session: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    scope: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    task_id: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    plan_step: Option<usize>,
    #[serde(skip_serializing_if = "Option::is_none")]
    client_id: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    client_name: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    client_version: Option<&'a str>,
    /// The repro loop this row belongs to; additive.
    #[serde(skip_serializing_if = "Option::is_none")]
    loop_id: Option<&'a str>,
    /// The holder identity that started the loop; additive.
    #[serde(skip_serializing_if = "Option::is_none")]
    started_by: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    duration_ms: Option<u64>,
    /// Closed outcome word: `"ok"`, `"refused"` or `"error"`. `ok`/`error_kind` keep their exact
    /// legacy meaning; the bounded one-line summary stays in `outcome`.
    #[serde(skip_serializing_if = "Option::is_none")]
    result: Option<&'a str>,
}

/// The append-only event log at `<data>/events.jsonl`.
///
/// Two lines per call: `begin` is written before dispatch, `end` after. Each line is one
/// `write_all` on an append handle while this lock is held, so two sessions cannot interleave halves
/// of a line. It is also the lock `terminal` takes when it writes `state.sessions`: the
/// session table and the side-effect record have one writer, so a create's row and its audit line
/// cannot be reordered by a concurrent close.
///
/// A failed write goes to stderr and never fails the call: after dispatch the capability
/// has already run, and a lost audit line must not turn a completed side effect into a request the
/// client retries.
///
/// The file is capped at [`AUDIT_MAX_BYTES`]. When the next line would cross the cap, the current
/// file is renamed to `events.1.jsonl` (replacing any previous `.1`) and a new `events.jsonl`
/// starts. One generation is kept, so disk use is at most about twice the cap; lines older than the
/// previous generation are discarded by design. If rotation fails, the line is still appended: a
/// growing audit is a worse warning than a missing one. A failed `begin` returns `false` and the
/// caller refuses the call; a failed `end` is reported and the call still returns, because after
/// dispatch the capability has already run.
pub(crate) struct Audit {
    path: PathBuf,
    rotated: PathBuf,
    max_bytes: u64,
    next_id: AtomicU64,
    append: Arc<tokio::sync::Mutex<()>>,
    /// Test-only failpoint: when set, the next `begin` write reports failure. It exercises the
    /// audit-gate rollback after `can_append` succeeded (the disk-full race) without changing
    /// production behavior; `cfg(test)` keeps the field out of the binary.
    #[cfg(test)]
    fail_next_begin: std::sync::atomic::AtomicBool,
}

impl Audit {
    pub(crate) fn new(data: &Path) -> Audit {
        Audit::with_cap(data.join("events.jsonl"), AUDIT_MAX_BYTES)
    }

    pub(super) fn with_cap(path: PathBuf, max_bytes: u64) -> Audit {
        Audit {
            rotated: path.with_extension("1.jsonl"),
            path,
            max_bytes,
            next_id: AtomicU64::new(1),
            append: Arc::new(tokio::sync::Mutex::new(())),
            #[cfg(test)]
            fail_next_begin: std::sync::atomic::AtomicBool::new(false),
        }
    }

    /// Test-only: make the next `begin` write fail after `can_append` has already succeeded.
    #[cfg(test)]
    pub(super) fn fail_next_begin(&self) {
        self.fail_next_begin
            .store(true, std::sync::atomic::Ordering::SeqCst);
    }

    /// The lock a capability that writes the state document shares with this log.
    pub(super) fn write_lock(&self) -> Arc<tokio::sync::Mutex<()>> {
        Arc::clone(&self.append)
    }

    pub(crate) fn next_id(&self) -> u64 {
        self.next_id.fetch_add(1, Ordering::Relaxed)
    }

    /// Whether the journal can be opened for appending right now. Derived from the same path,
    /// parent-directory creation and append open as [`Self::append_line`], used as a preflight
    /// before a call creates an auto task: an unwritable audit log must leave no side effect.
    pub(crate) async fn can_append(&self) -> bool {
        if let Some(parent) = self.path.parent() {
            if let Err(error) = tokio::fs::create_dir_all(parent).await {
                eprintln!(
                    "summrise-device: could not create the audit directory {}: {error}",
                    parent.display()
                );
                return false;
            }
        }
        match tokio::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(&self.path)
            .await
        {
            Ok(_) => true,
            Err(error) => {
                eprintln!(
                    "summrise-device: could not open {} for append: {error}",
                    self.path.display()
                );
                false
            }
        }
    }

    /// Append one entry ingress row - the entry's only audit line for a relayed call.
    ///
    /// The row's schema lives in [`crate::entry::audit`]; this is the narrow sink because the
    /// append handle and the rotation are private to this module. It is deliberately not a
    /// `begin`/`end` pair: the entry is not the decision point, so there is no decision to open or
    /// close, and the row carries no `decision` field at all.
    #[cfg_attr(not(test), allow(dead_code))]
    pub(crate) async fn record_entry_route(
        &self,
        row: &crate::entry::audit::EntryRouteRow<'_>,
    ) -> bool {
        self.append_line(row).await
    }

    /// Append one `mcp_stage` row: bounded phase timings for one MCP call (O10). Additive to the
    /// begin/end and ingress rows; carries no payload and no credential.
    pub(crate) async fn record_stage(&self, row: &crate::entry::audit::McpStageRow<'_>) -> bool {
        self.append_line(row).await
    }

    /// Append one control-role action row (`enroll`, `token`, `register`, `auth`, ...) to the
    /// same `events.jsonl`. The running hub's control state writes to the audit index instead
    /// (S4b); the offline ceremony and designate paths still record their one-shot action rows
    /// through this bridge.
    pub(crate) async fn record_control(&self, row: &summrise_control::audit::Entry<'_>) -> bool {
        self.append_line(row).await
    }

    /// Legacy spelling. Callers outside the MCP dispatch keep this signature and their
    /// byte-identical begin line: no `call` key is written when none was minted.
    #[allow(clippy::too_many_arguments)]
    pub(crate) async fn begin(
        &self,
        id: u64,
        ts_ms: i64,
        tool: &str,
        decision: &str,
        arrival: Arrival,
        peer: Option<&str>,
        token_id: Option<&str>,
        args: Option<&str>,
        txn: Option<&str>,
        bootstrap: bool,
    ) -> bool {
        self.begin_traced(
            id, ts_ms, tool, decision, arrival, peer, token_id, args, txn, None, bootstrap,
        )
        .await
    }

    /// The ops crosswalk spelling: one extra optional `call` join key on the begin line. It is
    /// `skip_serializing_if = None`, so adding it cannot break a reader of the old ten-field line.
    #[allow(clippy::too_many_arguments)]
    pub(crate) async fn begin_traced(
        &self,
        id: u64,
        ts_ms: i64,
        tool: &str,
        decision: &str,
        arrival: Arrival,
        peer: Option<&str>,
        token_id: Option<&str>,
        args: Option<&str>,
        txn: Option<&str>,
        call: Option<&str>,
        bootstrap: bool,
    ) -> bool {
        self.begin_enriched(
            id,
            ts_ms,
            tool,
            decision,
            arrival,
            peer,
            token_id,
            args,
            txn,
            call,
            bootstrap,
            &AuditIdentity::default(),
        )
        .await
    }

    /// The O9 begin spelling: the legacy line plus the identity facts that join the call to the
    /// group-scope audit row (holder, caller, credential, session, scope).
    #[allow(clippy::too_many_arguments)]
    pub(crate) async fn begin_enriched(
        &self,
        id: u64,
        ts_ms: i64,
        tool: &str,
        decision: &str,
        arrival: Arrival,
        peer: Option<&str>,
        token_id: Option<&str>,
        args: Option<&str>,
        txn: Option<&str>,
        call: Option<&str>,
        bootstrap: bool,
        identity: &AuditIdentity<'_>,
    ) -> bool {
        self.append_line(&AuditBegin {
            id,
            ts_ms,
            event: "begin",
            tool: audit_tool(tool),
            decision,
            transport: arrival.as_str(),
            peer,
            token_id,
            args,
            txn,
            call,
            bootstrap: bootstrap.then_some(true),
            refused: None,
            holder_kind: identity.holder_kind,
            holder_id: identity.holder_id,
            caller_device_id: identity.caller_device_id,
            credential_kind: identity.credential_kind,
            credential_id: identity.credential_id,
            session: identity.session,
            scope: identity.scope,
            task_id: identity.task_id,
            plan_step: identity.plan_step,
            client_id: identity.client_id,
            client_name: identity.client_name,
            client_version: identity.client_version,
            loop_id: identity.loop_id,
            started_by: identity.started_by,
        })
        .await
    }

    /// One begin row for a call that was refused before it ran: the closed reason is recorded and
    /// there is no end row, because nothing was dispatched.
    pub(crate) async fn begin_refused(
        &self,
        tool: &str,
        reason: &'static str,
        arrival: Arrival,
        peer: Option<&str>,
        call: Option<&str>,
    ) -> bool {
        self.append_line(&AuditBegin {
            id: self.next_id(),
            ts_ms: crate::http::now_ms(),
            event: "begin",
            tool: audit_tool(tool),
            decision: "refuse",
            transport: arrival.as_str(),
            peer,
            token_id: None,
            args: None,
            txn: None,
            call,
            bootstrap: None,
            refused: Some(reason),
            holder_kind: None,
            holder_id: None,
            caller_device_id: None,
            credential_kind: None,
            credential_id: None,
            session: None,
            scope: None,
            task_id: None,
            plan_step: None,
            client_id: None,
            client_name: None,
            client_version: None,
            loop_id: None,
            started_by: None,
        })
        .await
    }

    #[allow(clippy::too_many_arguments)]
    pub(crate) async fn end(
        &self,
        id: u64,
        ts_ms: i64,
        ok: bool,
        error_kind: Option<&str>,
        arrival: Arrival,
        peer: Option<&str>,
        token_id: Option<&str>,
        outcome: Option<&str>,
        run_id: Option<&str>,
        txn: Option<&str>,
    ) {
        self.end_enriched(
            id,
            ts_ms,
            ok,
            error_kind,
            arrival,
            peer,
            token_id,
            outcome,
            run_id,
            txn,
            &AuditIdentity::default(),
            None,
            None,
        )
        .await;
    }

    /// The O9 end spelling: the legacy line plus holder/caller, credential, session, duration,
    /// trace join key, tool and the closed result word.
    ///
    /// On a failed call with no one-line outcome summary, `outcome` falls back to the closed
    /// result word ("refused" / "error") so every end row names its outcome without changing any
    /// successful row's summary.
    #[allow(clippy::too_many_arguments)]
    pub(crate) async fn end_enriched(
        &self,
        id: u64,
        ts_ms: i64,
        ok: bool,
        error_kind: Option<&str>,
        arrival: Arrival,
        peer: Option<&str>,
        token_id: Option<&str>,
        outcome: Option<&str>,
        run_id: Option<&str>,
        txn: Option<&str>,
        identity: &AuditIdentity<'_>,
        duration_ms: Option<u64>,
        result: Option<&'static str>,
    ) {
        let outcome = match outcome {
            Some(outcome) => Some(outcome),
            None if !ok => result,
            None => None,
        };
        let _written = self
            .append_line(&AuditEnd {
                id,
                ts_ms,
                event: "end",
                ok,
                error_kind,
                run_id,
                transport: arrival.as_str(),
                peer,
                token_id,
                outcome,
                txn,
                tool: identity.tool,
                call: identity.call,
                holder_kind: identity.holder_kind,
                holder_id: identity.holder_id,
                caller_device_id: identity.caller_device_id,
                credential_kind: identity.credential_kind,
                credential_id: identity.credential_id,
                session: identity.session,
                scope: identity.scope,
                task_id: identity.task_id,
                plan_step: identity.plan_step,
                client_id: identity.client_id,
                client_name: identity.client_name,
                client_version: identity.client_version,
                loop_id: identity.loop_id,
                started_by: identity.started_by,
                duration_ms,
                result,
            })
            .await;
    }

    /// Append one bounded `refusal.aggregate` row: the audit record of suppressed refusals the
    /// O9 limiter folded together (never a per-request pair).
    pub(crate) async fn record_refusal_aggregate(
        &self,
        row: &super::refusal::RefusalAggregateRow,
    ) -> bool {
        self.append_line(row).await
    }

    /// Append one local operator row (`approval.requested` / `approval.decided`,
    /// `operator.paused` / `operator.resumed`, `handover*`, `approval.policy.updated`,
    /// `task.ended_by_operator`): a closed-set JSON object written under the same append lock and
    /// rotation as every call row. Answers whether the row is on disk; callers that must not
    /// change state or answer a decision refuse when it is not.
    pub(crate) async fn record_operator_row(&self, row: &serde_json::Value) -> bool {
        self.append_line(row).await
    }

    async fn append_line<T: Serialize>(&self, entry: &T) -> bool {
        let mut line = match serde_json::to_string(entry) {
            Ok(line) => line,
            Err(error) => {
                eprintln!("summrise-device: could not serialize an audit line: {error}");
                return false;
            }
        };
        line.push('\n');

        let _writing = self.append.lock().await;
        if let Some(parent) = self.path.parent() {
            if let Err(error) = tokio::fs::create_dir_all(parent).await {
                eprintln!(
                    "summrise-device: could not create the audit directory {}: {error}",
                    parent.display()
                );
                return false;
            }
        }
        if let Err(error) = self.rotate_if_needed(line.len() as u64).await {
            eprintln!(
                "summrise-device: could not rotate {}: {error}",
                self.path.display()
            );
        }
        let result = async {
            let mut file = tokio::fs::OpenOptions::new()
                .create(true)
                .append(true)
                .open(&self.path)
                .await?;
            file.write_all(line.as_bytes()).await?;
            // `tokio::fs::File::write_all` returns once the bytes are in its blocking task's
            // buffer, not once the OS write has completed. `flush` waits for that operation, so an
            // awaited `begin` really is a line on the file before dispatch can run.
            file.flush().await
        }
        .await;
        if let Err(error) = result {
            eprintln!(
                "summrise-device: could not append to {}: {error}",
                self.path.display()
            );
            return false;
        }
        true
    }

    async fn rotate_if_needed(&self, incoming: u64) -> std::io::Result<()> {
        let current = match tokio::fs::metadata(&self.path).await {
            Ok(metadata) => metadata.len(),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(()),
            Err(error) => return Err(error),
        };
        if current == 0 || current.saturating_add(incoming) <= self.max_bytes {
            return Ok(());
        }

        match tokio::fs::remove_file(&self.rotated).await {
            Ok(()) => {}
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => return Err(error),
        }
        tokio::fs::rename(&self.path, &self.rotated).await
    }
}

impl DeviceServer {
    /// Append one target-side `mcp_stage` row (O10): admission, execution and encoding times for
    /// one mesh-forwarded MCP call, with its trace and cause.
    pub(crate) async fn record_target_stage(
        &self,
        row: &crate::entry::audit::McpStageRow<'_>,
    ) -> bool {
        self.audit.record_stage(row).await
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) async fn audit_begin(
        &self,
        id: u64,
        ts_ms: i64,
        tool: &str,
        decision: &str,
        arrival: Arrival,
        peer: Option<&str>,
        token_id: Option<&str>,
        args: Option<&str>,
        txn: Option<&TxnId>,
        call: Option<&str>,
        bootstrap: bool,
    ) -> bool {
        self.audit
            .begin_traced(
                id,
                ts_ms,
                tool,
                decision,
                arrival,
                peer,
                token_id,
                args,
                txn.map(TxnId::as_str),
                call,
                bootstrap,
            )
            .await
    }

    /// The O9 begin half: the legacy `audit_begin` plus the identity facts.
    #[allow(clippy::too_many_arguments)]
    pub(super) async fn audit_begin_enriched(
        &self,
        id: u64,
        ts_ms: i64,
        tool: &str,
        decision: &str,
        arrival: Arrival,
        peer: Option<&str>,
        token_id: Option<&str>,
        args: Option<&str>,
        txn: Option<&TxnId>,
        call: Option<&str>,
        bootstrap: bool,
        identity: &AuditIdentity<'_>,
    ) -> bool {
        #[cfg(test)]
        if self
            .audit
            .fail_next_begin
            .swap(false, std::sync::atomic::Ordering::SeqCst)
        {
            return false;
        }
        self.audit
            .begin_enriched(
                id,
                ts_ms,
                tool,
                decision,
                arrival,
                peer,
                token_id,
                args,
                txn.map(TxnId::as_str),
                call,
                bootstrap,
                identity,
            )
            .await
    }

    /// Publish one half of a call's journal pair, when this process has a journal.
    ///
    /// §4.2 of the architecture: a call is exactly two events, `call.started` and then
    /// `call.finished` or `call.denied`, both carrying the same `trace.call`, so a reader can always
    /// pair them. The pair is the device journal's record of what ran here; the console's audit line
    /// for the same proxied call carries the same trace, which is what lets a reader join the two
    /// records instead of guessing from timestamps. `subject` names the device when the caller knows
    /// it, and `payload` is the facts the row needs: the tool, and the outcome when it has one.
    pub(super) fn publish_call_event(
        &self,
        kind: &str,
        call: &str,
        subject: Option<Value>,
        payload: Value,
    ) -> Option<u64> {
        let bus = self.bus.as_ref()?;
        let envelope = bus
            .publish_traced(
                summrise_bus::Plane::Control,
                kind,
                subject,
                Some(call),
                payload,
            )
            .ok()?;
        Some(envelope.seq)
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) async fn audit_end(
        &self,
        id: u64,
        ok: bool,
        error_kind: Option<&'static str>,
        arrival: Arrival,
        peer: Option<&str>,
        token_id: Option<&str>,
        outcome: Option<&str>,
        run_id: Option<&str>,
        txn: Option<&TxnId>,
    ) {
        self.audit
            .end(
                id,
                crate::http::now_ms(),
                ok,
                error_kind,
                arrival,
                peer,
                token_id,
                outcome,
                run_id,
                txn.map(TxnId::as_str),
            )
            .await;
    }

    /// The O9 end half: the legacy `audit_end` plus holder/caller, credential, session, duration,
    /// trace join key, tool and the closed result word.
    #[allow(clippy::too_many_arguments)]
    pub(super) async fn audit_end_enriched(
        &self,
        id: u64,
        ok: bool,
        error_kind: Option<&'static str>,
        arrival: Arrival,
        peer: Option<&str>,
        token_id: Option<&str>,
        outcome: Option<&str>,
        run_id: Option<&str>,
        txn: Option<&TxnId>,
        identity: &AuditIdentity<'_>,
        duration_ms: u64,
        result: &'static str,
    ) {
        self.audit
            .end_enriched(
                id,
                crate::http::now_ms(),
                ok,
                error_kind,
                arrival,
                peer,
                token_id,
                outcome,
                run_id,
                txn.map(TxnId::as_str),
                identity,
                Some(duration_ms),
                Some(result),
            )
            .await;
    }

    /// Write the aggregate rows the O9 refusal limiter produced for one tool (best effort: a failed
    /// aggregate write must not turn a refusal into a different answer).
    pub(super) async fn audit_refusal_aggregates(
        &self,
        tool: &str,
        mut rows: Vec<super::refusal::RefusalAggregateRow>,
    ) {
        if rows.is_empty() {
            return;
        }
        super::refusal::name_aggregates(&mut rows, tool);
        for row in &rows {
            let _ = self.audit.record_refusal_aggregate(row).await;
        }
    }

    pub(super) fn next_call_id(&self) -> u64 {
        self.audit.next_id()
    }

    /// Open the one audit pair a mesh stream runs under (C5a-S3, trace joined by S2): the
    /// `begin` half at open, the `end` half in [`Self::audit_stream_close`] at terminal frame or
    /// disconnect — one pair per stream, exactly the unary call's shape, never one pair per
    /// chunk. `trace` is the 32-hex stream trace the entry's `entry_route` row also carries, so a
    /// reader can join the entry row and the target pair on `call == trace`. Returns the pair's
    /// id, or `None` when the log refused the `begin` (the caller refuses the open, as the unary
    /// audit gate does).
    pub(crate) async fn audit_stream_open(
        &self,
        tool: &str,
        arrival: Arrival,
        peer: Option<&str>,
        args: Option<&str>,
        trace: Option<&str>,
    ) -> Option<u64> {
        let id = self.next_call_id();
        let allowed = self
            .audit_begin(
                id,
                crate::http::now_ms(),
                tool,
                "allow",
                arrival,
                peer,
                None,
                args,
                None,
                trace,
                false,
            )
            .await;
        allowed.then_some(id)
    }

    /// Write one refused stream-open audit pair: the stream door's refusal before any
    /// chunk, carrying the same `trace` the entry minted (when the open named one).
    /// One deny pair per refused open, never an allow begin and never one pair per chunk.
    pub(crate) async fn audit_stream_refused(
        &self,
        tool: &str,
        error_kind: &'static str,
        arrival: Arrival,
        peer: Option<&str>,
        trace: Option<&str>,
    ) {
        let id = self.next_call_id();
        let now_ms = crate::http::now_ms();
        self.audit_begin(
            id, now_ms, tool, "deny", arrival, peer, None, None, None, trace, false,
        )
        .await;
        self.audit_end(
            id,
            false,
            Some(error_kind),
            arrival,
            peer,
            None,
            None,
            None,
            None,
        )
        .await;
    }

    /// Close the pair [`Self::audit_stream_open`] opened: `ok` with no kind for a
    /// clean end, or the closed failure kind for fault/revoked/disconnect.
    pub(crate) async fn audit_stream_close(
        &self,
        id: u64,
        ok: bool,
        error_kind: Option<&'static str>,
        arrival: Arrival,
        peer: Option<&str>,
    ) {
        self.audit_end(id, ok, error_kind, arrival, peer, None, None, None, None)
            .await;
    }

    /// Open the one audit pair an admitted internal unary read runs under (S4b T2): the `begin`
    /// half with the read's trace as its joining `call` key, the `end` half in
    /// [`Self::audit_read_close`]. Exactly one pair per admitted read, never one per row.
    pub(crate) async fn audit_read_open(
        &self,
        tool: &str,
        arrival: Arrival,
        peer: Option<&str>,
        trace: Option<&str>,
    ) -> Option<u64> {
        let id = self.next_call_id();
        let allowed = self
            .audit_begin(
                id,
                crate::http::now_ms(),
                tool,
                "allow",
                arrival,
                peer,
                None,
                None,
                None,
                trace,
                false,
            )
            .await;
        allowed.then_some(id)
    }

    /// Close the pair [`Self::audit_read_open`] opened: `ok` with no kind for a document the
    /// target answered, or the closed failure kind for a capability refusal or a document over
    /// the frame bound.
    pub(crate) async fn audit_read_close(
        &self,
        id: u64,
        ok: bool,
        error_kind: Option<&'static str>,
        arrival: Arrival,
        peer: Option<&str>,
    ) {
        self.audit_end(id, ok, error_kind, arrival, peer, None, None, None, None)
            .await;
    }

    pub(crate) async fn audit_refused(
        &self,
        tool: &str,
        error_kind: &'static str,
        arrival: Arrival,
        peer: Option<&str>,
    ) {
        let id = self.next_call_id();
        let now_ms = crate::http::now_ms();
        self.audit_begin(
            id, now_ms, tool, "deny", arrival, peer, None, None, None, None, false,
        )
        .await;
        self.audit_end(
            id,
            false,
            Some(error_kind),
            arrival,
            peer,
            None,
            None,
            None,
            None,
        )
        .await;
    }

    /// Write the refusal pair, count it against the resolved transaction, and publish the denied
    /// half. One path for every denial before dispatch, so no branch can lose the transaction.
    #[allow(clippy::too_many_arguments)]
    pub(super) async fn audit_denial<'a>(
        &self,
        id: u64,
        tool: &str,
        decision: &str,
        kind: &'static str,
        arrival: Arrival,
        peer: Option<&str>,
        token_id: Option<&str>,
        args: Option<&str>,
        counted: Option<&TxnId>,
        audit_txn: Option<&TxnId>,
        trace: &'a str,
        subject: Option<Value>,
        identity: &AuditIdentity<'a>,
        started_ms: i64,
        event: Value,
    ) -> Option<u64> {
        let now_ms = crate::http::now_ms();
        let duration_ms = now_ms.saturating_sub(started_ms).max(0) as u64;
        let end_identity = AuditIdentity {
            call: Some(trace),
            ..*identity
        };
        if let Some(txn) = counted {
            self.txns.touch(txn, now_ms);
            self.txns.record_refusal(txn);
        }
        self.audit_begin_enriched(
            id,
            now_ms,
            tool,
            decision,
            arrival,
            peer,
            token_id,
            args,
            audit_txn,
            Some(trace),
            false,
            identity,
        )
        .await;
        self.audit_end_enriched(
            id,
            false,
            Some(kind),
            arrival,
            peer,
            token_id,
            None,
            None,
            audit_txn,
            &end_identity,
            duration_ms,
            "refused",
        )
        .await;
        self.publish_call_event("call.denied", trace, subject, event)
    }
}
