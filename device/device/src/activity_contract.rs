#![allow(dead_code)]
//! Task 1 owns the contract before its caller adapters land; unused-here is expected until then.

//! Pure, serializable Activity Contract V1 primitives.
//!
//! This module deliberately has no dependency on the device's policy or runtime modules. Callers
//! adapt their facts into these DTOs and inject display-time formatting; projection itself performs
//! no I/O and reads no host clock.

use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashMap};

/// The workspace feed's maximum event window.
pub(crate) const WORKSPACE_EVENTS: usize = 50;

/// The source fields needed to pair audit calls without importing an adapter's row type.
pub(crate) trait CallPairLine {
    fn call_id(&self) -> Option<u64>;
    fn event_kind(&self) -> Option<&str>;
}

/// One begin position and its optional end position in the source audit window.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct CallPairIndices {
    pub(crate) begin: usize,
    pub(crate) end: Option<usize>,
}

impl CallPairLine for AuditLineV1 {
    fn call_id(&self) -> Option<u64> {
        Some(self.id)
    }

    fn event_kind(&self) -> Option<&str> {
        Some(self.event.as_str())
    }
}

/// Pair begins in source order. A repeated id starts a new call; an unattached end stays orphaned.
pub(crate) fn call_pair_indices<T: CallPairLine>(audit: &[T]) -> Vec<CallPairIndices> {
    let mut calls: Vec<CallPairIndices> = Vec::new();
    let mut pending: HashMap<u64, usize> = HashMap::new();
    for (index, line) in audit.iter().enumerate() {
        let Some(id) = line.call_id() else {
            continue;
        };
        match line.event_kind() {
            Some("begin") => {
                pending.insert(id, calls.len());
                calls.push(CallPairIndices {
                    begin: index,
                    end: None,
                });
            }
            Some("end") => {
                if let Some(call) = pending.remove(&id).and_then(|index| calls.get_mut(index)) {
                    call.end = Some(index);
                }
            }
            _ => {}
        }
    }
    calls
}

/// The transaction and Terminal-argument fields used for proven Session attribution.
pub(crate) trait SessionAttributionLine {
    fn tool(&self) -> Option<&str>;
    fn txn(&self) -> Option<&str>;
    fn args(&self) -> Option<&str>;
}

/// The transaction fields used for proven Session attribution.
pub(crate) trait SessionAttributionTxn {
    fn id(&self) -> &str;
    fn session(&self) -> Option<&str>;
    /// A device-scope transaction's stable work-session id, when it has one.
    fn work_session(&self) -> Option<&str>;
}

impl SessionAttributionLine for AuditLineV1 {
    fn tool(&self) -> Option<&str> {
        self.tool.as_deref()
    }

    fn txn(&self) -> Option<&str> {
        self.txn.as_deref()
    }

    fn args(&self) -> Option<&str> {
        self.args.as_deref()
    }
}

impl SessionAttributionTxn for TxnFactV1 {
    fn id(&self) -> &str {
        &self.id
    }

    fn session(&self) -> Option<&str> {
        self.session.as_deref()
    }

    fn work_session(&self) -> Option<&str> {
        self.work_session.as_deref()
    }
}

/// Closed semantic resource groups shared by the activity profiles.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub(crate) enum ResourceGroup {
    Terminal,
    Browser,
    Files,
    Runs,
    Other,
}

impl ResourceGroup {
    pub(crate) fn from_tool(tool: &str) -> Self {
        if tool.starts_with("terminal.") {
            Self::Terminal
        } else if tool.starts_with("browser.") {
            Self::Browser
        } else if tool.starts_with("files.") {
            Self::Files
        } else if tool.starts_with("runs.") {
            Self::Runs
        } else {
            Self::Other
        }
    }

    fn as_str(self) -> &'static str {
        match self {
            Self::Terminal => "terminal",
            Self::Browser => "browser",
            Self::Files => "files",
            Self::Runs => "runs",
            Self::Other => "other",
        }
    }
}

/// Closed semantic call states. A refusal remains distinct from an ordinary failure.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub(crate) enum CallStatus {
    Running,
    Ok,
    Failed,
    Refused,
    Unknown,
}

/// Attribution carried by a canonical event, never inferred from a credential.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub(crate) enum ActivityActorV1 {
    Console,
    Client,
    Session,
    Unknown,
}

/// The minimal live-Session facts the projection needs.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct SessionFactsV1 {
    pub(crate) kind: String,
    pub(crate) shell: String,
    pub(crate) id: String,
    pub(crate) holder: String,
    pub(crate) goal: Option<String>,
    pub(crate) goal_by: Option<String>,
    pub(crate) open_txn: Option<String>,
    pub(crate) open_purpose: Option<String>,
    pub(crate) last_call: Option<String>,
    pub(crate) last_call_at_ms: Option<u64>,
    pub(crate) alive: bool,
}

/// The minimal transaction facts used for Session selection and attribution.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct TxnFactV1 {
    pub(crate) id: String,
    pub(crate) purpose: String,
    pub(crate) author: String,
    pub(crate) session: Option<String>,
    /// Stable id for device-scope work; additive and absent on historical records.
    #[serde(default)]
    pub(crate) work_session: Option<String>,
    pub(crate) state: String,
    pub(crate) reason: Option<String>,
    pub(crate) started_at_ms: u64,
    pub(crate) ended_at_ms: Option<u64>,
    pub(crate) calls: u64,
    pub(crate) failures: u64,
    pub(crate) refusals: u64,
    pub(crate) duration_ms: u64,
    pub(crate) retained: bool,
}

/// One bounded audit line. Unknown source fields are ignored during deserialization.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct AuditLineV1 {
    pub(crate) id: u64,
    pub(crate) ts_ms: u64,
    pub(crate) event: String,
    pub(crate) tool: Option<String>,
    pub(crate) decision: Option<String>,
    pub(crate) transport: Option<String>,
    pub(crate) args: Option<String>,
    pub(crate) txn: Option<String>,
    pub(crate) ok: Option<bool>,
    pub(crate) outcome: Option<String>,
    pub(crate) error_kind: Option<String>,
    pub(crate) run_id: Option<String>,
}

/// Token-free, serializable input to the workspace projection.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct WorkspaceFactsV1 {
    pub(crate) source_boot: String,
    /// The request's observation instant, supplied for future elapsed-time fields.
    #[allow(dead_code)]
    pub(crate) now_ms: u64,
    pub(crate) sessions: Vec<SessionFactsV1>,
    pub(crate) txns: Vec<TxnFactV1>,
    pub(crate) audit: Option<Vec<AuditLineV1>>,
    pub(crate) audit_truncated: bool,
}

/// The selected Session and bounded page requested by a workspace caller.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct WorkspaceQueryV1 {
    pub(crate) requested_session: Option<String>,
    pub(crate) limit: usize,
}

/// One Session in the workspace selector, including transaction-only history.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct WorkspaceSessionV1 {
    pub(crate) id: String,
    pub(crate) kind: String,
    pub(crate) shell: String,
    pub(crate) holder: String,
    pub(crate) goal: Option<String>,
    pub(crate) goal_by: Option<String>,
    pub(crate) state: String,
    pub(crate) open_txn: Option<String>,
    pub(crate) open_purpose: Option<String>,
    pub(crate) last_call: Option<String>,
    pub(crate) last_call_at_ms: Option<u64>,
    pub(crate) alive: bool,
    pub(crate) started_at_ms: u64,
}

/// One AI operation in the workspace feed, with boot-scoped stable identity.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct WorkspaceEventV1 {
    pub(crate) id: u64,
    pub(crate) at_ms: u64,
    pub(crate) time: String,
    pub(crate) tool: String,
    pub(crate) group: ResourceGroup,
    pub(crate) summary: String,
    pub(crate) status: CallStatus,
    pub(crate) session: Option<String>,
    pub(crate) txn: Option<String>,
    pub(crate) args: String,
    pub(crate) outcome: String,
    pub(crate) source_boot: String,
    pub(crate) key: String,
}

/// Counts over the whole filtered workspace window, not only the returned page.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct WorkspaceCountsV1 {
    pub(crate) calls: usize,
    pub(crate) failures: usize,
    pub(crate) refusals: usize,
}

impl WorkspaceCountsV1 {
    fn add(&mut self, event: &WorkspaceEventV1) {
        self.calls += 1;
        match event.status {
            CallStatus::Failed => self.failures += 1,
            CallStatus::Refused => self.refusals += 1,
            _ => {}
        }
    }
}

/// The additive v1 workspace projection. Existing field names are retained.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct WorkspaceViewV1 {
    pub(crate) schema_version: u32,
    pub(crate) selected_session: Option<String>,
    pub(crate) machine_work: bool,
    pub(crate) missing_session: bool,
    pub(crate) audit_unreadable: bool,
    pub(crate) sessions: Vec<WorkspaceSessionV1>,
    pub(crate) events: Vec<WorkspaceEventV1>,
    pub(crate) counts: WorkspaceCountsV1,
    pub(crate) truncated: bool,
}

/// Canonical event semantics shared by profiles before legacy wire adaptation.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct ActivityEventV1 {
    pub(crate) key: String,
    pub(crate) source_boot: String,
    pub(crate) call_id: Option<u64>,
    pub(crate) source_seq: u64,
    pub(crate) end_seq: Option<u64>,
    pub(crate) at_ms: u64,
    pub(crate) ended_at_ms: Option<u64>,
    pub(crate) tool: String,
    pub(crate) group: ResourceGroup,
    pub(crate) summary: String,
    pub(crate) status: CallStatus,
    pub(crate) session: Option<String>,
    pub(crate) txn: Option<String>,
    pub(crate) args_summary: Option<String>,
    pub(crate) outcome_summary: Option<String>,
    pub(crate) actor: Option<ActivityActorV1>,
}

/// A canonical call plus the exact bounded source strings legacy adapters retain.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct CanonicalActivityRecordV1 {
    pub(crate) event: ActivityEventV1,
    pub(crate) decision: Option<String>,
    pub(crate) transport: Option<String>,
    pub(crate) args: String,
    pub(crate) outcome: String,
    pub(crate) error_kind: Option<String>,
    pub(crate) run_id: Option<String>,
    pub(crate) duration_ms: u64,
    pub(crate) started: String,
}

/// Contract-owned mirror of the existing Device Activity row. It imports no transcript module.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct ActivityRowV1 {
    pub(crate) id: u64,
    pub(crate) seq: u64,
    pub(crate) end_seq: Option<u64>,
    pub(crate) at_ms: u64,
    pub(crate) time: String,
    pub(crate) started: String,
    pub(crate) duration_ms: u64,
    pub(crate) running: bool,
    pub(crate) tool: String,
    pub(crate) verb: String,
    pub(crate) group: String,
    pub(crate) decision: String,
    pub(crate) status: String,
    pub(crate) failed: bool,
    pub(crate) caller: String,
    pub(crate) args: String,
    pub(crate) outcome: String,
    pub(crate) error: String,
    pub(crate) run_id: String,
    pub(crate) session: String,
    pub(crate) turn: bool,
    pub(crate) turn_label: String,
}

/// Display-time port. Implementations may use machine-local time; the contract never does.
pub(crate) trait TimeFormatter {
    fn time(&self, at_ms: u64) -> Option<String>;
    fn date_time(&self, at_ms: u64) -> Option<String>;
}

/// Preserve the existing Session-selection precedence exactly.
pub(crate) fn select_session(
    sessions: &[SessionFactsV1],
    txns: &[TxnFactV1],
    requested: Option<&str>,
) -> Option<String> {
    if let Some(id) = requested {
        return record_names_session(sessions, txns, id).then(|| id.to_owned());
    }
    if let Some(session) = newest_live_session(sessions, txns, true) {
        return Some(session.id.clone());
    }
    if let Some(session) = newest_live_session(sessions, txns, false) {
        return Some(session.id.clone());
    }
    txns.iter()
        .filter(|txn| txn.session.is_some() || txn.work_session.is_some())
        .max_by(|left, right| {
            left.started_at_ms
                .cmp(&right.started_at_ms)
                .then_with(|| left.id.cmp(&right.id))
        })
        .and_then(|txn| txn.session.clone().or_else(|| txn.work_session.clone()))
}

fn record_names_session(sessions: &[SessionFactsV1], txns: &[TxnFactV1], id: &str) -> bool {
    sessions.iter().any(|session| session.id == id)
        || txns.iter().any(|txn| {
            txn.session.as_deref() == Some(id) || txn.work_session.as_deref() == Some(id)
        })
}

fn newest_live_session<'a>(
    sessions: &'a [SessionFactsV1],
    txns: &[TxnFactV1],
    working_only: bool,
) -> Option<&'a SessionFactsV1> {
    sessions
        .iter()
        .filter(|session| session.alive)
        .filter(|session| !working_only || session.open_txn.is_some())
        .max_by(|left, right| {
            left.last_call_at_ms
                .unwrap_or(0)
                .cmp(&right.last_call_at_ms.unwrap_or(0))
                // A millisecond tie is not a reason to prefer a larger id: the Session whose open
                // transaction started later is the newer transaction-backed work (F09).
                .then_with(|| open_txn_started(txns, left).cmp(&open_txn_started(txns, right)))
                .then_with(|| left.id.cmp(&right.id))
        })
}

fn open_txn_started(txns: &[TxnFactV1], session: &SessionFactsV1) -> u64 {
    session
        .open_txn
        .as_deref()
        .and_then(|id| txns.iter().find(|txn| txn.id == id))
        .map(|txn| txn.started_at_ms)
        .unwrap_or(0)
}

/// Project the bounded audit tail into the selected Session or Machine work.
///
/// Counts describe the whole filtered window. Only the returned event page is capped, and the
/// audit's own cut remains visible even when this filter has fewer than fifty events.
pub(crate) fn project(
    facts: &WorkspaceFactsV1,
    query: &WorkspaceQueryV1,
    time: &dyn TimeFormatter,
) -> WorkspaceViewV1 {
    let sessions = workspace_sessions(facts);
    let selected_session = (query.requested_session.as_deref() != Some("machine"))
        .then(|| {
            select_session(
                &facts.sessions,
                &facts.txns,
                query.requested_session.as_deref(),
            )
        })
        .flatten();
    let machine_work = query.requested_session.as_deref() == Some("machine")
        || (query.requested_session.is_none() && selected_session.is_none());
    let missing_session = query.requested_session.is_some()
        && query.requested_session.as_deref() != Some("machine")
        && selected_session.is_none();

    let mut events = if missing_session {
        Vec::new()
    } else {
        workspace_events(facts, selected_session.as_deref(), machine_work, time)
    };
    let mut counts = WorkspaceCountsV1::default();
    for event in &events {
        counts.add(event);
    }
    let cap = query.limit.min(WORKSPACE_EVENTS);
    let truncated = facts.audit_truncated || events.len() > cap;
    events.truncate(cap);

    WorkspaceViewV1 {
        schema_version: 1,
        selected_session,
        machine_work,
        missing_session,
        audit_unreadable: facts.audit.is_none(),
        sessions,
        events,
        counts,
        truncated,
    }
}

fn workspace_sessions(facts: &WorkspaceFactsV1) -> Vec<WorkspaceSessionV1> {
    let mut sessions: BTreeMap<String, WorkspaceSessionV1> = BTreeMap::new();
    let mut working: BTreeMap<&str, &TxnFactV1> = BTreeMap::new();
    for txn in facts.txns.iter().filter(|txn| txn.state == "working") {
        let Some(id) = txn.session.as_deref().filter(|id| !id.is_empty()) else {
            continue;
        };
        if working
            .get(id)
            .is_none_or(|current| txn.started_at_ms > current.started_at_ms)
        {
            working.insert(id, txn);
        }
    }
    for live in &facts.sessions {
        let started_at_ms = facts
            .txns
            .iter()
            .filter(|txn| txn.session.as_deref() == Some(live.id.as_str()))
            .map(|txn| txn.started_at_ms)
            .min()
            .or(live.last_call_at_ms)
            .unwrap_or(0);
        let state = if live.open_txn.is_some() {
            "working"
        } else if !live.alive {
            "closed"
        } else if live.last_call.is_some() || live.last_call_at_ms.is_some() {
            "idle"
        } else {
            "created"
        };
        sessions.insert(
            live.id.clone(),
            WorkspaceSessionV1 {
                id: live.id.clone(),
                kind: live.kind.clone(),
                shell: live.shell.clone(),
                holder: live.holder.clone(),
                goal: live.goal.clone(),
                goal_by: live.goal_by.clone(),
                state: state.to_owned(),
                open_txn: live.open_txn.clone(),
                open_purpose: live.open_purpose.clone(),
                last_call: live.last_call.clone(),
                last_call_at_ms: live.last_call_at_ms,
                alive: live.alive,
                started_at_ms,
            },
        );
    }
    for txn in &facts.txns {
        let Some(id) = txn.session.as_deref().filter(|id| !id.is_empty()) else {
            continue;
        };
        let recorded_only = !sessions.contains_key(id);
        let session = sessions
            .entry(id.to_owned())
            .or_insert_with(|| WorkspaceSessionV1 {
                id: id.to_owned(),
                kind: String::new(),
                shell: String::new(),
                holder: txn.author.clone(),
                goal: None,
                goal_by: None,
                state: "closed".to_owned(),
                open_txn: None,
                open_purpose: None,
                last_call: None,
                last_call_at_ms: None,
                alive: false,
                started_at_ms: txn.started_at_ms,
            });
        session.started_at_ms = session.started_at_ms.min(txn.started_at_ms);
        if recorded_only {
            if let Some(open) = working.get(id) {
                session.state = "working".to_owned();
                session.open_txn = Some(open.id.clone());
                session.open_purpose = Some(open.purpose.clone());
            }
        }
    }
    let mut work_txns: BTreeMap<&str, Vec<&TxnFactV1>> = BTreeMap::new();
    for txn in &facts.txns {
        if let Some(id) = txn.work_session.as_deref().filter(|id| !id.is_empty()) {
            work_txns.entry(id).or_default().push(txn);
        }
    }
    for (id, records) in work_txns {
        if sessions.contains_key(id) {
            continue;
        }
        let holder = records
            .iter()
            .max_by(|left, right| {
                left.started_at_ms
                    .cmp(&right.started_at_ms)
                    .then_with(|| left.id.cmp(&right.id))
            })
            .map(|txn| txn.author.clone())
            .unwrap_or_default();
        let open = records
            .iter()
            .filter(|txn| txn.state == "working")
            .max_by(|left, right| {
                left.started_at_ms
                    .cmp(&right.started_at_ms)
                    .then_with(|| left.id.cmp(&right.id))
            });
        let started_at_ms = records
            .iter()
            .map(|txn| txn.started_at_ms)
            .min()
            .unwrap_or(0);
        sessions.insert(
            id.to_owned(),
            WorkspaceSessionV1 {
                id: id.to_owned(),
                kind: "work".to_owned(),
                shell: String::new(),
                holder,
                goal: open.map(|txn| txn.purpose.clone()),
                goal_by: open.map(|txn| txn.author.clone()),
                state: if open.is_some() { "working" } else { "closed" }.to_owned(),
                open_txn: open.map(|txn| txn.id.clone()),
                open_purpose: open.map(|txn| txn.purpose.clone()),
                last_call: None,
                last_call_at_ms: None,
                alive: false,
                started_at_ms,
            },
        );
    }
    let mut sessions: Vec<WorkspaceSessionV1> = sessions.into_values().collect();
    sessions.sort_by(|left, right| {
        right
            .started_at_ms
            .cmp(&left.started_at_ms)
            .then_with(|| right.id.cmp(&left.id))
    });
    sessions
}

fn workspace_events(
    facts: &WorkspaceFactsV1,
    selected_session: Option<&str>,
    machine_work: bool,
    time: &dyn TimeFormatter,
) -> Vec<WorkspaceEventV1> {
    let Some(audit) = facts.audit.as_deref() else {
        return Vec::new();
    };
    let mut events = Vec::new();
    for (index, (begin, end)) in call_pairs(audit).into_iter().enumerate() {
        let Some(tool) = begin.tool.as_deref().filter(|tool| !tool.is_empty()) else {
            continue;
        };
        if is_polling_read(tool) {
            continue;
        }
        let session = session_for_row(begin, &facts.txns);
        if machine_work {
            if session.is_some() {
                continue;
            }
        } else if session.as_deref() != selected_session {
            continue;
        }
        let at_ms = begin.ts_ms;
        let txn = begin
            .txn
            .as_deref()
            .or_else(|| end.and_then(|end| end.txn.as_deref()))
            .filter(|txn| !txn.is_empty())
            .map(str::to_owned);
        let args = begin.args.clone().unwrap_or_default();
        let source_boot = facts.source_boot.clone();
        events.push((
            at_ms,
            index,
            WorkspaceEventV1 {
                id: begin.id,
                at_ms,
                time: time.time(at_ms).unwrap_or_default(),
                tool: tool.to_owned(),
                group: ResourceGroup::from_tool(tool),
                summary: event_summary(tool, &args),
                status: call_status(
                    begin.decision.as_deref(),
                    end.is_some(),
                    end.and_then(|line| line.ok),
                ),
                session,
                txn,
                args,
                outcome: end.and_then(|end| end.outcome.clone()).unwrap_or_default(),
                key: format!("{source_boot}:{}", begin.id),
                source_boot,
            },
        ));
    }
    events.sort_by(|left, right| right.0.cmp(&left.0).then_with(|| right.1.cmp(&left.1)));
    events.into_iter().map(|(_, _, event)| event).collect()
}

fn call_pairs(audit: &[AuditLineV1]) -> Vec<(&AuditLineV1, Option<&AuditLineV1>)> {
    call_pair_indices(audit)
        .into_iter()
        .map(|pair| (&audit[pair.begin], pair.end.map(|index| &audit[index])))
        .collect()
}

fn is_polling_read(tool: &str) -> bool {
    matches!(
        tool,
        "terminal.read" | "terminal.resize" | "browser.cast" | "browser.screenshot"
    )
}

pub(crate) fn call_status(decision: Option<&str>, ended: bool, ok: Option<bool>) -> CallStatus {
    // An explicitly unknown decision stays unknown; it is never upgraded to success.
    if decision == Some("unknown") {
        CallStatus::Unknown
    } else if matches!(decision, Some("deny" | "ask")) {
        CallStatus::Refused
    } else if !ended {
        CallStatus::Running
    } else if ok == Some(true) {
        CallStatus::Ok
    } else {
        CallStatus::Failed
    }
}

fn event_summary(tool: &str, args: &str) -> String {
    let argument = |name: &str| {
        args.split_whitespace()
            .find_map(|part| part.strip_prefix(name))
            .filter(|value| !value.is_empty())
    };
    match tool {
        "browser.open" => argument("url=")
            .map(|url| format!("Opened {url}"))
            .unwrap_or_else(|| "Opened a browser page".to_owned()),
        "browser.eval" => "Operated a browser page".to_owned(),
        "terminal.write" => "Typed into a terminal".to_owned(),
        "terminal.create" => "Opened a terminal".to_owned(),
        "terminal.close" => "Closed a terminal".to_owned(),
        "browser.navigate" => "Navigated a browser page".to_owned(),
        "browser.close" => "Closed a browser tab".to_owned(),
        "browser.shutdown" => "Stopped the browser".to_owned(),
        "files.read" => "Read a file".to_owned(),
        "files.write" => "Wrote a file".to_owned(),
        "files.list" => "Listed files".to_owned(),
        "runs.exec" => "Ran a command".to_owned(),
        "runs.list" => "Listed runs".to_owned(),
        "runs.get" => "Read a run".to_owned(),
        "runs.status" => "Checked a run's status".to_owned(),
        "forward.add" => "Added a forward rule".to_owned(),
        "forward.remove" => "Removed a forward rule".to_owned(),
        "forward.list" => "Listed forward rules".to_owned(),
        "monitor.add" => "Started watching an endpoint".to_owned(),
        "monitor.remove" => "Stopped watching an endpoint".to_owned(),
        "monitor.list" => "Listed watches".to_owned(),
        "monitor.probe" => "Probed an endpoint".to_owned(),
        "monitor.status" => "Read a watch's status".to_owned(),
        "screen.capture" => "Captured the screen".to_owned(),
        "state.get" => "Read device state".to_owned(),
        // Unknown tools keep their raw name; no meaning is invented for them.
        _ => tool.to_owned(),
    }
}

/// The Session an audit row worked on, from its transaction or a Terminal argument.
pub(crate) fn session_for_row<L: SessionAttributionLine, T: SessionAttributionTxn>(
    line: &L,
    txns: &[T],
) -> Option<String> {
    let tool = line.tool()?;
    if tool.starts_with("txn.") {
        return None;
    }
    if let Some(session) = line
        .txn()
        .filter(|txn| !txn.is_empty())
        .and_then(|id| txns.iter().find(|txn| txn.id() == id))
        .and_then(|txn| txn.session().or_else(|| txn.work_session()))
        .filter(|session| !session.is_empty())
    {
        return Some(session.to_owned());
    }
    if !tool.starts_with("terminal.") {
        return None;
    }
    line.args()?
        .split_whitespace()
        .find_map(|part| part.strip_prefix("session="))
        .filter(|session| !session.is_empty())
        .map(str::to_owned)
}

/// A device profile adapter cannot invent a numeric identity for a non-device record.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum ActivityAdapterError {
    MissingCallId,
}

/// Workspace wire adaptation: canonical Browser and refusal semantics are retained.
pub(crate) struct WorkspaceProfileAdapter;

impl WorkspaceProfileAdapter {
    pub(crate) fn adapt(
        record: &CanonicalActivityRecordV1,
        time: &dyn TimeFormatter,
    ) -> Result<WorkspaceEventV1, ActivityAdapterError> {
        let event = &record.event;
        let call_id = event.call_id.ok_or(ActivityAdapterError::MissingCallId)?;
        Ok(WorkspaceEventV1 {
            id: call_id,
            at_ms: event.at_ms,
            time: time.time(event.at_ms).unwrap_or_default(),
            tool: event.tool.clone(),
            group: event.group,
            summary: event.summary.clone(),
            status: event.status,
            session: event.session.clone(),
            txn: event.txn.clone(),
            args: record.args.clone(),
            outcome: record.outcome.clone(),
            source_boot: event.source_boot.clone(),
            key: event.key.clone(),
        })
    }
}

/// Activity wire adaptation: Browser becomes `other`; an ended refusal becomes `failed`.
pub(crate) struct ActivityProfileAdapter;

impl ActivityProfileAdapter {
    pub(crate) fn adapt(
        record: &CanonicalActivityRecordV1,
        time: &dyn TimeFormatter,
    ) -> Result<ActivityRowV1, ActivityAdapterError> {
        let event = &record.event;
        let call_id = event.call_id.ok_or(ActivityAdapterError::MissingCallId)?;
        let running = event.end_seq.is_none() && event.ended_at_ms.is_none();
        let status = if running {
            "running"
        } else if event.status == CallStatus::Ok {
            "ok"
        } else {
            "failed"
        };
        let failed = status == "failed";
        Ok(ActivityRowV1 {
            id: call_id,
            seq: event.source_seq,
            end_seq: event.end_seq,
            at_ms: event.at_ms,
            time: time.time(event.at_ms).unwrap_or_default(),
            started: record.started.clone(),
            duration_ms: record.duration_ms,
            running,
            tool: event.tool.clone(),
            verb: tool_verb(&event.tool).to_owned(),
            group: if event.group == ResourceGroup::Browser {
                "other".to_owned()
            } else {
                event.group.as_str().to_owned()
            },
            decision: record.decision.clone().unwrap_or_default(),
            status: status.to_owned(),
            failed,
            caller: record.transport.clone().unwrap_or_default(),
            args: record.args.clone(),
            outcome: record.outcome.clone(),
            error: record.error_kind.clone().unwrap_or_default(),
            run_id: record.run_id.clone().unwrap_or_default(),
            session: activity_session(&event.tool, &record.args),
            turn: false,
            turn_label: String::new(),
        })
    }
}

pub(crate) fn activity_session(tool: &str, args: &str) -> String {
    if tool.starts_with("terminal.") {
        args.strip_prefix("session=").unwrap_or("").to_owned()
    } else {
        String::new()
    }
}

fn tool_verb(tool: &str) -> &'static str {
    match tool {
        "runs.exec" => "run a command",
        "runs.get" => "read a run",
        "runs.list" => "list runs",
        "runs.status" => "check a run's status",
        "terminal.open" | "terminal.create" => "open a terminal",
        "terminal.write" => "type into a terminal",
        "terminal.read" => "read a terminal",
        "terminal.close" => "close a terminal",
        "files.read" => "read a file",
        "files.write" => "write a file",
        "files.list" => "list files",
        "screen.capture" => "look at the screen",
        "state.get" => "read device state",
        "browser.open" => "open a browser",
        "browser.navigate" => "navigate a browser",
        "monitor.add" => "watch an endpoint",
        "monitor.list" => "list watches",
        "monitor.probe" => "probe an endpoint",
        "monitor.remove" => "stop watching an endpoint",
        "monitor.status" => "read a watch's status",
        "forward.add" => "add a forward rule",
        "forward.remove" => "remove a forward rule",
        "forward.list" => "list forward rules",
        _ => "",
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde::Deserialize;
    use std::collections::BTreeMap;

    const MANIFEST: &str = include_str!("../../activity-contract/v1/fixtures/manifest.json");
    const WORKSPACE_BROWSER_REFUSED: &str =
        include_str!("../../activity-contract/v1/fixtures/workspace-browser-refused.json");
    const ACTIVITY_BROWSER_REFUSED: &str =
        include_str!("../../activity-contract/v1/fixtures/activity-browser-refused.json");
    const WORKSPACE_BROWSER_FAILED: &str =
        include_str!("../../activity-contract/v1/fixtures/workspace-browser-failed.json");
    const ACTIVITY_BROWSER_FAILED: &str =
        include_str!("../../activity-contract/v1/fixtures/activity-browser-failed.json");
    const WORKSPACE_TERMINAL_REFUSED: &str =
        include_str!("../../activity-contract/v1/fixtures/workspace-terminal-refused.json");
    const ACTIVITY_TERMINAL_REFUSED: &str =
        include_str!("../../activity-contract/v1/fixtures/activity-terminal-refused.json");
    const WORKSPACE_EMPTY_UNREADABLE: &str =
        include_str!("../../activity-contract/v1/fixtures/workspace-empty-unreadable.json");
    const WORKSPACE_RUNNING_UPDATE: &str =
        include_str!("../../activity-contract/v1/fixtures/workspace-running-update.json");
    const ACTIVITY_UNKNOWN_TOOL: &str =
        include_str!("../../activity-contract/v1/fixtures/activity-unknown-tool.json");
    const WORKSPACE_WORK_SESSIONS: &str =
        include_str!("../../activity-contract/v1/fixtures/workspace-work-sessions.json");
    const WORKSPACE_OPERATIONS: &str =
        include_str!("../../activity-contract/v1/fixtures/workspace-operations.json");

    const COMPILED_FIXTURES: &[(&str, &str)] = &[
        ("activity-browser-failed.json", ACTIVITY_BROWSER_FAILED),
        ("activity-browser-refused.json", ACTIVITY_BROWSER_REFUSED),
        ("activity-terminal-refused.json", ACTIVITY_TERMINAL_REFUSED),
        ("activity-unknown-tool.json", ACTIVITY_UNKNOWN_TOOL),
        ("workspace-browser-failed.json", WORKSPACE_BROWSER_FAILED),
        ("workspace-browser-refused.json", WORKSPACE_BROWSER_REFUSED),
        (
            "workspace-empty-unreadable.json",
            WORKSPACE_EMPTY_UNREADABLE,
        ),
        ("workspace-operations.json", WORKSPACE_OPERATIONS),
        ("workspace-running-update.json", WORKSPACE_RUNNING_UPDATE),
        (
            "workspace-terminal-refused.json",
            WORKSPACE_TERMINAL_REFUSED,
        ),
        ("workspace-work-sessions.json", WORKSPACE_WORK_SESSIONS),
    ];

    #[derive(Clone, Deserialize)]
    struct FixedTime {
        time: String,
        date_time: String,
    }

    struct FixtureTimeFormatter {
        labels: BTreeMap<u64, FixedTime>,
    }

    impl FixtureTimeFormatter {
        fn from_labels(labels: &BTreeMap<String, FixedTime>) -> Self {
            Self {
                labels: labels
                    .iter()
                    .map(|(at_ms, label)| (at_ms.parse::<u64>().unwrap(), label.clone()))
                    .collect(),
            }
        }
    }

    impl TimeFormatter for FixtureTimeFormatter {
        fn time(&self, at_ms: u64) -> Option<String> {
            self.labels.get(&at_ms).map(|label| label.time.clone())
        }

        fn date_time(&self, at_ms: u64) -> Option<String> {
            self.labels.get(&at_ms).map(|label| label.date_time.clone())
        }
    }

    #[derive(Deserialize)]
    struct ProjectionFixture {
        schema_version: u32,
        profile: String,
        source_boot: String,
        facts: WorkspaceFactsV1,
        query: WorkspaceQueryV1,
        time_labels: BTreeMap<String, FixedTime>,
        expected: serde_json::Value,
    }

    #[derive(Deserialize)]
    struct AdapterFixture {
        schema_version: u32,
        profile: String,
        source_boot: String,
        canonical: CanonicalActivityRecordV1,
        time_labels: BTreeMap<String, FixedTime>,
        expected_workspace: Option<serde_json::Value>,
        expected_activity: Option<serde_json::Value>,
    }

    fn projection_fixture(source: &str) -> ProjectionFixture {
        serde_json::from_str(source).unwrap()
    }

    fn adapter_fixture(source: &str) -> AdapterFixture {
        serde_json::from_str(source).unwrap()
    }

    fn formatter(labels: &BTreeMap<String, FixedTime>) -> FixtureTimeFormatter {
        FixtureTimeFormatter::from_labels(labels)
    }

    fn assert_json(actual: impl serde::Serialize, expected: &serde_json::Value) {
        assert_eq!(serde_json::to_value(actual).unwrap(), *expected);
    }

    fn session(
        id: &str,
        alive: bool,
        last_call_at_ms: Option<u64>,
        open_txn: Option<&str>,
    ) -> SessionFactsV1 {
        SessionFactsV1 {
            kind: "pty".to_owned(),
            shell: "sh".to_owned(),
            id: id.to_owned(),
            holder: "the panel".to_owned(),
            goal: None,
            goal_by: None,
            open_txn: open_txn.map(str::to_owned),
            open_purpose: open_txn.map(|_| "fixture work".to_owned()),
            last_call: last_call_at_ms.map(|_| "terminal.write".to_owned()),
            last_call_at_ms,
            alive,
        }
    }

    fn txn(id: &str, session_id: &str, started_at_ms: u64, state: &str) -> TxnFactV1 {
        TxnFactV1 {
            id: id.to_owned(),
            purpose: "fixture work".to_owned(),
            author: "the panel".to_owned(),
            session: Some(session_id.to_owned()),
            work_session: None,
            state: state.to_owned(),
            reason: None,
            started_at_ms,
            ended_at_ms: None,
            calls: 1,
            failures: 0,
            refusals: 0,
            duration_ms: 0,
            retained: true,
        }
    }

    fn audit_line(
        id: u64,
        event: &str,
        tool: Option<&str>,
        decision: Option<&str>,
        ok: Option<bool>,
    ) -> AuditLineV1 {
        AuditLineV1 {
            id,
            ts_ms: id,
            event: event.to_owned(),
            tool: tool.map(str::to_owned),
            decision: decision.map(str::to_owned),
            transport: None,
            args: None,
            txn: None,
            ok,
            outcome: None,
            error_kind: None,
            run_id: None,
        }
    }

    #[test]
    fn call_pair_indices_preserve_restart_and_orphan_semantics() {
        let audit = vec![
            audit_line(9, "end", None, None, Some(true)),
            audit_line(7, "begin", Some("terminal.write"), Some("allow"), None),
            audit_line(8, "begin", Some("runs.exec"), Some("allow"), None),
            audit_line(8, "end", None, None, Some(false)),
            audit_line(7, "begin", Some("files.read"), Some("allow"), None),
            audit_line(7, "end", None, None, Some(true)),
        ];

        assert_eq!(
            call_pair_indices(&audit),
            vec![
                CallPairIndices {
                    begin: 1,
                    end: None
                },
                CallPairIndices {
                    begin: 2,
                    end: Some(3),
                },
                CallPairIndices {
                    begin: 4,
                    end: Some(5),
                },
            ]
        );
        let pairs: Vec<_> = call_pairs(&audit)
            .into_iter()
            .map(|(begin, end)| (begin.id, end.map(|line| line.id)))
            .collect();
        assert_eq!(pairs, vec![(7, None), (8, Some(8)), (7, Some(7))]);
    }

    #[test]
    fn session_attribution_prefers_transaction_then_terminal_arguments() {
        let txns = vec![txn("txn-a", "session-txn", 10, "working")];
        let mut browser = audit_line(1, "begin", Some("browser.open"), Some("allow"), None);
        browser.txn = Some("txn-a".to_owned());
        browser.args = Some("session=argument-only".to_owned());
        let mut terminal = audit_line(2, "begin", Some("terminal.write"), Some("allow"), None);
        terminal.args = Some("session=session-argument command=echo fixture".to_owned());
        let mut file = audit_line(3, "begin", Some("files.write"), Some("allow"), None);
        file.args = Some("session=argument-only path=/tmp/fixture".to_owned());
        let mut declaration = audit_line(4, "begin", Some("txn.begin"), None, None);
        declaration.txn = Some("txn-a".to_owned());

        assert_eq!(
            session_for_row(&browser, &txns).as_deref(),
            Some("session-txn")
        );
        assert_eq!(
            session_for_row(&terminal, &txns).as_deref(),
            Some("session-argument")
        );
        assert_eq!(session_for_row(&file, &txns), None);
        assert_eq!(session_for_row(&declaration, &txns), None);
    }

    #[test]
    fn work_session_ids_attribute_rows_without_guessing() {
        let mut work = txn("txn-work", "unused", 10, "working");
        work.session = None;
        work.work_session = Some("work-bee001-1".to_owned());
        let mut both = work.clone();
        both.id = "txn-both".to_owned();
        both.session = Some("session-terminal".to_owned());
        let mut blank = txn("txn-blank", "unused", 12, "closed");
        blank.session = None;
        blank.work_session = None;
        let bound = txn("txn-bound", "session-bound", 11, "working");
        let txns = vec![work.clone(), both, blank.clone(), bound];

        let mut browser = audit_line(1, "begin", Some("browser.open"), Some("allow"), None);
        browser.txn = Some("txn-work".to_owned());
        browser.args = Some("session=argument-only".to_owned());
        let mut files = audit_line(2, "begin", Some("files.read"), Some("allow"), None);
        files.txn = Some("txn-work".to_owned());
        let mut blank_row = audit_line(3, "begin", Some("files.list"), Some("allow"), None);
        blank_row.txn = Some("txn-blank".to_owned());
        blank_row.args = Some("session=argument-only".to_owned());
        let mut declaration = audit_line(4, "begin", Some("txn.begin"), None, None);
        declaration.txn = Some("txn-work".to_owned());
        let mut bound_row = audit_line(5, "begin", Some("browser.eval"), Some("allow"), None);
        bound_row.txn = Some("txn-both".to_owned());

        assert_eq!(
            session_for_row(&browser, &txns).as_deref(),
            Some("work-bee001-1")
        );
        assert_eq!(
            session_for_row(&files, &txns).as_deref(),
            Some("work-bee001-1")
        );
        assert_eq!(session_for_row(&blank_row, &txns), None);
        assert_eq!(session_for_row(&declaration, &txns), None);
        assert_eq!(
            session_for_row(&bound_row, &txns).as_deref(),
            Some("session-terminal")
        );
        assert_eq!(
            select_session(&[], &txns, Some("work-bee001-1")),
            Some("work-bee001-1".to_owned())
        );
        assert_eq!(
            select_session(&[], &txns, Some("work-bee001-missing")),
            None
        );
        assert_eq!(
            select_session(&[], &[work], None),
            Some("work-bee001-1".to_owned())
        );
    }

    #[test]
    fn work_session_projection_selects_only_the_recorded_stream() {
        let fixture = projection_fixture(WORKSPACE_WORK_SESSIONS);
        let time = formatter(&fixture.time_labels);
        let view = project(&fixture.facts, &fixture.query, &time);
        assert_json(&view, &fixture.expected);

        assert_eq!(view.selected_session.as_deref(), Some("work-bee001-1"));
        assert_eq!(view.events.len(), 1);
        assert_eq!(view.events[0].session.as_deref(), Some("work-bee001-1"));
        assert!(view
            .sessions
            .iter()
            .any(|session| session.id == "work-bee001-2" && session.kind == "work"));
        assert!(view
            .events
            .iter()
            .all(|event| event.session.as_deref() != Some("session-terminal")));

        let missing_query = WorkspaceQueryV1 {
            requested_session: Some("work-bee001-missing".to_owned()),
            limit: 50,
        };
        let missing = project(&fixture.facts, &missing_query, &time);
        assert!(missing.missing_session);
        assert_eq!(missing.selected_session, None);
        assert!(missing.events.is_empty());
    }

    #[test]
    fn pre_existing_fixture_views_stay_identical() {
        for (name, source) in COMPILED_FIXTURES {
            let value: serde_json::Value = serde_json::from_str(source).unwrap();
            if value.get("expected").is_none() {
                continue;
            }
            let fixture = projection_fixture(source);
            let time = formatter(&fixture.time_labels);
            assert_eq!(
                serde_json::to_value(project(&fixture.facts, &fixture.query, &time)).unwrap(),
                fixture.expected,
                "{name}"
            );
        }
    }

    #[test]
    fn operation_summary_uses_exact_wording_and_honest_status() {
        let fixture = projection_fixture(WORKSPACE_OPERATIONS);
        let time = formatter(&fixture.time_labels);
        let view = project(&fixture.facts, &fixture.query, &time);
        assert_json(&view, &fixture.expected);

        // Newest first: unknown tool, state, screen refusal, monitor failure,
        // forward refusal, runs success.
        let expected = [
            ("plugin.inspect", "plugin.inspect", CallStatus::Unknown),
            ("state.get", "Read device state", CallStatus::Ok),
            ("screen.capture", "Captured the screen", CallStatus::Refused),
            ("monitor.probe", "Probed an endpoint", CallStatus::Failed),
            ("forward.add", "Added a forward rule", CallStatus::Refused),
            ("runs.exec", "Ran a command", CallStatus::Ok),
        ];
        assert_eq!(view.events.len(), expected.len());
        for (event, (tool, summary, status)) in view.events.iter().zip(expected) {
            assert_eq!(event.tool, tool, "tool");
            assert_eq!(event.summary, summary, "{tool} summary");
            assert_eq!(event.status, status, "{tool} status");
            for word in ["Successfully", "Succeeded", "Completed", "Done"] {
                assert!(
                    !event.summary.contains(word),
                    "{tool} summary claims success: {}",
                    event.summary
                );
            }
            if matches!(status, CallStatus::Refused | CallStatus::Failed) {
                assert_ne!(event.status, CallStatus::Ok, "{tool} must not read as ok");
            }
        }
    }

    #[test]
    fn operation_summary_covers_the_full_operation_catalog() {
        for (tool, expected) in [
            ("runs.exec", "Ran a command"),
            ("runs.list", "Listed runs"),
            ("runs.get", "Read a run"),
            ("runs.status", "Checked a run's status"),
            ("forward.add", "Added a forward rule"),
            ("forward.remove", "Removed a forward rule"),
            ("forward.list", "Listed forward rules"),
            ("monitor.add", "Started watching an endpoint"),
            ("monitor.remove", "Stopped watching an endpoint"),
            ("monitor.list", "Listed watches"),
            ("monitor.probe", "Probed an endpoint"),
            ("monitor.status", "Read a watch's status"),
            ("screen.capture", "Captured the screen"),
            ("state.get", "Read device state"),
        ] {
            assert_eq!(event_summary(tool, ""), expected, "{tool}");
        }
        // Unknown tools keep their raw name; no meaning is invented for them.
        assert_eq!(event_summary("plugin.inspect", ""), "plugin.inspect");
        assert_eq!(
            event_summary("browser.open", "url=https://example.invalid/"),
            "Opened https://example.invalid/"
        );
    }

    #[test]
    fn operation_summary_tool_verb_catalog_matches_the_node_checker() {
        for (tool, expected) in [
            ("runs.exec", "run a command"),
            ("runs.list", "list runs"),
            ("runs.get", "read a run"),
            ("runs.status", "check a run's status"),
            ("forward.add", "add a forward rule"),
            ("forward.remove", "remove a forward rule"),
            ("forward.list", "list forward rules"),
            ("monitor.add", "watch an endpoint"),
            ("monitor.remove", "stop watching an endpoint"),
            ("monitor.list", "list watches"),
            ("monitor.probe", "probe an endpoint"),
            ("monitor.status", "read a watch's status"),
            ("screen.capture", "look at the screen"),
            ("state.get", "read device state"),
        ] {
            assert_eq!(tool_verb(tool), expected, "{tool}");
        }
        assert_eq!(tool_verb("plugin.inspect"), "");
    }

    #[test]
    fn the_status_verb_is_present_in_both_catalogues() {
        // The two exact strings the Rust/Node parity gate must agree on. A `runs.status` row must
        // read as a bounded check, never as a run that this call executed.
        assert_eq!(event_summary("runs.status", ""), "Checked a run's status");
        assert_eq!(tool_verb("runs.status"), "check a run's status");
    }

    #[test]
    fn canonical_classification_keeps_closed_groups_and_status_rules() {
        for (tool, expected) in [
            ("terminal.write", ResourceGroup::Terminal),
            ("browser.open", ResourceGroup::Browser),
            ("files.read", ResourceGroup::Files),
            ("runs.exec", ResourceGroup::Runs),
            ("mystery.tool", ResourceGroup::Other),
        ] {
            assert_eq!(ResourceGroup::from_tool(tool), expected, "{tool}");
        }
        for (decision, ended, ok, expected) in [
            (Some("deny"), false, None, CallStatus::Refused),
            (Some("ask"), true, Some(true), CallStatus::Refused),
            (Some("allow"), false, None, CallStatus::Running),
            (None, false, None, CallStatus::Running),
            (Some("allow"), true, Some(true), CallStatus::Ok),
            (Some("allow"), true, Some(false), CallStatus::Failed),
            (Some("allow"), true, None, CallStatus::Failed),
            (Some("unknown"), true, Some(true), CallStatus::Unknown),
        ] {
            assert_eq!(
                call_status(decision, ended, ok),
                expected,
                "decision={decision:?}, ended={ended}, ok={ok:?}"
            );
        }
    }

    #[test]
    fn select_session_preserves_explicit_live_working_newest_and_unknown_precedence() {
        let mut sessions = vec![
            session("session-dead", false, Some(900), Some("txn-dead")),
            session("session-old", true, Some(100), None),
            session("session-working", true, Some(200), Some("txn-working")),
            session("session-newer", true, Some(300), None),
        ];
        let txns = vec![
            txn("txn-dead", "session-dead", 800, "working"),
            txn("txn-working", "session-working", 700, "working"),
            txn("txn-history", "session-history", 1_000, "closed"),
        ];

        assert_eq!(
            select_session(&sessions, &txns, Some("session-old")),
            Some("session-old".to_owned())
        );
        assert_eq!(
            select_session(&sessions, &txns, Some("session-dead")),
            Some("session-dead".to_owned())
        );
        assert_eq!(select_session(&sessions, &txns, Some("missing")), None);
        assert_eq!(
            select_session(&sessions, &txns, None),
            Some("session-working".to_owned())
        );

        sessions[2].open_txn = None;
        sessions[2].open_purpose = None;
        assert_eq!(
            select_session(&sessions, &txns, None),
            Some("session-newer".to_owned())
        );

        for live in &mut sessions {
            live.alive = false;
        }
        assert_eq!(
            select_session(&sessions, &txns, None),
            Some("session-history".to_owned())
        );
    }

    #[test]
    fn select_session_prefers_the_newer_open_transaction_on_a_last_call_tie() {
        let at = 1_761_566_400_000u64;
        let sessions = vec![
            session("session-2", true, Some(at), Some("txn-old")),
            session("session-1", true, Some(at), Some("txn-new")),
        ];
        let txns = vec![
            txn("txn-old", "session-2", at - 1_000, "working"),
            txn("txn-new", "session-1", at, "working"),
        ];
        assert_eq!(
            select_session(&sessions, &txns, None),
            Some("session-1".to_owned()),
            "the same last-call millisecond still prefers the newer transaction"
        );
    }

    #[test]
    fn project_emits_boot_scoped_keys_and_preserves_running_update_identity() {
        let fixture = projection_fixture(WORKSPACE_RUNNING_UPDATE);
        let time = formatter(&fixture.time_labels);
        let view = project(&fixture.facts, &fixture.query, &time);

        assert_eq!(fixture.schema_version, 1);
        assert_eq!(view.schema_version, 1);
        assert_json(&view, &fixture.expected);
        let event = &view.events[0];
        assert_eq!(event.id, 7);
        assert_eq!(event.source_boot, "boot-fixture-a");
        assert_eq!(event.key, "boot-fixture-a:7");
        assert_eq!(event.status, CallStatus::Running);

        let mut updated = fixture.facts.clone();
        updated.audit.as_mut().unwrap().push(AuditLineV1 {
            id: 7,
            ts_ms: 1_700_000_002_000,
            event: "end".to_owned(),
            tool: None,
            decision: None,
            transport: None,
            args: None,
            txn: Some("txn-fixture".to_owned()),
            ok: Some(true),
            outcome: Some("finished".to_owned()),
            error_kind: None,
            run_id: None,
        });
        let finished = project(&updated, &fixture.query, &time);
        assert_eq!(finished.events[0].key, event.key);
        assert_eq!(finished.events[0].status, CallStatus::Ok);
        assert_eq!(finished.events[0].outcome, "finished");

        updated.source_boot = "boot-fixture-b".to_owned();
        let restarted = project(&updated, &fixture.query, &time);
        assert_eq!(restarted.events[0].id, event.id);
        assert_eq!(restarted.events[0].key, "boot-fixture-b:7");
        assert_ne!(restarted.events[0].key, event.key);
    }

    #[test]
    fn workspace_and_activity_adapters_preserve_browser_and_refusal_mappings() {
        let workspace_browser_refused = adapter_fixture(WORKSPACE_BROWSER_REFUSED);
        let activity_browser_refused = adapter_fixture(ACTIVITY_BROWSER_REFUSED);
        let workspace_browser_failed = adapter_fixture(WORKSPACE_BROWSER_FAILED);
        let activity_browser_failed = adapter_fixture(ACTIVITY_BROWSER_FAILED);
        let workspace_terminal_refused = adapter_fixture(WORKSPACE_TERMINAL_REFUSED);
        let activity_terminal_refused = adapter_fixture(ACTIVITY_TERMINAL_REFUSED);

        assert_json(
            WorkspaceProfileAdapter::adapt(
                &workspace_browser_refused.canonical,
                &formatter(&workspace_browser_refused.time_labels),
            )
            .unwrap(),
            workspace_browser_refused
                .expected_workspace
                .as_ref()
                .unwrap(),
        );
        assert_json(
            ActivityProfileAdapter::adapt(
                &activity_browser_refused.canonical,
                &formatter(&activity_browser_refused.time_labels),
            )
            .unwrap(),
            activity_browser_refused.expected_activity.as_ref().unwrap(),
        );
        assert_json(
            WorkspaceProfileAdapter::adapt(
                &workspace_browser_failed.canonical,
                &formatter(&workspace_browser_failed.time_labels),
            )
            .unwrap(),
            workspace_browser_failed
                .expected_workspace
                .as_ref()
                .unwrap(),
        );
        assert_json(
            ActivityProfileAdapter::adapt(
                &activity_browser_failed.canonical,
                &formatter(&activity_browser_failed.time_labels),
            )
            .unwrap(),
            activity_browser_failed.expected_activity.as_ref().unwrap(),
        );
        assert_json(
            WorkspaceProfileAdapter::adapt(
                &workspace_terminal_refused.canonical,
                &formatter(&workspace_terminal_refused.time_labels),
            )
            .unwrap(),
            workspace_terminal_refused
                .expected_workspace
                .as_ref()
                .unwrap(),
        );
        assert_json(
            ActivityProfileAdapter::adapt(
                &activity_terminal_refused.canonical,
                &formatter(&activity_terminal_refused.time_labels),
            )
            .unwrap(),
            activity_terminal_refused
                .expected_activity
                .as_ref()
                .unwrap(),
        );

        let browser = WorkspaceProfileAdapter::adapt(
            &workspace_browser_refused.canonical,
            &formatter(&workspace_browser_refused.time_labels),
        )
        .unwrap();
        assert_eq!(browser.group, ResourceGroup::Browser);
        assert_eq!(browser.status, CallStatus::Refused);
        let browser_row = ActivityProfileAdapter::adapt(
            &activity_browser_refused.canonical,
            &formatter(&activity_browser_refused.time_labels),
        )
        .unwrap();
        assert_eq!(browser_row.group, "other");
        assert_eq!(browser_row.status, "failed");
        assert_eq!(browser_row.decision, "deny");
        assert!(browser_row.failed);

        let terminal = WorkspaceProfileAdapter::adapt(
            &workspace_terminal_refused.canonical,
            &formatter(&workspace_terminal_refused.time_labels),
        )
        .unwrap();
        assert_eq!(terminal.group, ResourceGroup::Terminal);
        assert_eq!(terminal.status, CallStatus::Refused);
        let terminal_row = ActivityProfileAdapter::adapt(
            &activity_terminal_refused.canonical,
            &formatter(&activity_terminal_refused.time_labels),
        )
        .unwrap();
        assert_eq!(terminal_row.group, "terminal");
        assert_eq!(terminal_row.status, "failed");

        for (workspace, activity) in [
            (&workspace_browser_refused, &activity_browser_refused),
            (&workspace_browser_failed, &activity_browser_failed),
            (&workspace_terminal_refused, &activity_terminal_refused),
        ] {
            assert_eq!(
                serde_json::to_value(&workspace.canonical).unwrap(),
                serde_json::to_value(&activity.canonical).unwrap()
            );
        }
    }

    #[test]
    fn activity_adapter_limits_session_to_terminal_arguments() {
        let workspace_browser = adapter_fixture(WORKSPACE_BROWSER_REFUSED);
        let activity_browser = adapter_fixture(ACTIVITY_BROWSER_REFUSED);
        let workspace = WorkspaceProfileAdapter::adapt(
            &workspace_browser.canonical,
            &formatter(&workspace_browser.time_labels),
        )
        .unwrap();
        let activity = ActivityProfileAdapter::adapt(
            &activity_browser.canonical,
            &formatter(&activity_browser.time_labels),
        )
        .unwrap();
        assert_eq!(workspace.session.as_deref(), Some("session-fixture"));
        assert!(activity.session.is_empty());

        let terminal = adapter_fixture(ACTIVITY_TERMINAL_REFUSED);
        let terminal =
            ActivityProfileAdapter::adapt(&terminal.canonical, &formatter(&terminal.time_labels))
                .unwrap();
        assert_eq!(terminal.session, "session-fixture");
    }

    #[test]
    fn profile_adapters_reject_missing_call_identity() {
        let mut fixture = adapter_fixture(WORKSPACE_BROWSER_REFUSED);
        fixture.canonical.event.call_id = None;
        let time = formatter(&fixture.time_labels);

        assert_eq!(
            WorkspaceProfileAdapter::adapt(&fixture.canonical, &time),
            Err(ActivityAdapterError::MissingCallId)
        );
        assert_eq!(
            ActivityProfileAdapter::adapt(&fixture.canonical, &time),
            Err(ActivityAdapterError::MissingCallId)
        );
    }

    #[test]
    fn project_uses_injected_time_labels_and_never_reads_host_time() {
        let fixture = projection_fixture(WORKSPACE_RUNNING_UPDATE);
        let time = formatter(&fixture.time_labels);
        let view = project(&fixture.facts, &fixture.query, &time);

        assert_eq!(view.events[0].at_ms, 1_700_000_000_000);
        assert_eq!(view.events[0].time, "22:13:20");
        assert_eq!(
            time.date_time(1_700_000_000_000).as_deref(),
            Some("2023-11-14 22:13:20")
        );
    }

    #[test]
    fn project_distinguishes_empty_unreadable_machine_missing_and_truncated() {
        let fixture = projection_fixture(WORKSPACE_EMPTY_UNREADABLE);
        let time = formatter(&fixture.time_labels);
        let unreadable = project(&fixture.facts, &fixture.query, &time);
        assert_json(&unreadable, &fixture.expected);
        assert!(unreadable.audit_unreadable);
        assert!(unreadable.machine_work);
        assert!(!unreadable.truncated);

        let mut empty = fixture.facts.clone();
        empty.audit = Some(Vec::new());
        let empty = project(&empty, &fixture.query, &time);
        assert!(!empty.audit_unreadable);
        assert!(empty.machine_work);
        assert!(empty.events.is_empty());
        assert!(!empty.truncated);

        let missing_query = WorkspaceQueryV1 {
            requested_session: Some("session-missing".to_owned()),
            limit: 50,
        };
        let missing = project(&fixture.facts, &missing_query, &time);
        assert!(missing.missing_session);
        assert!(!missing.machine_work);
        assert_eq!(missing.selected_session, None);
        assert!(missing.events.is_empty());

        let mut truncated = fixture.facts.clone();
        truncated.audit_truncated = true;
        assert!(project(&truncated, &fixture.query, &time).truncated);

        let running = projection_fixture(WORKSPACE_RUNNING_UPDATE);
        let capped_query = WorkspaceQueryV1 {
            requested_session: running.query.requested_session.clone(),
            limit: 0,
        };
        let capped = project(
            &running.facts,
            &capped_query,
            &formatter(&running.time_labels),
        );
        assert!(capped.events.is_empty());
        assert_eq!(capped.counts.calls, 1);
        assert!(capped.truncated);
    }

    #[test]
    fn canonical_fixture_manifest_matches_compiled_set_and_outputs() {
        let manifest: serde_json::Value = serde_json::from_str(MANIFEST).unwrap();
        assert_eq!(manifest["schema_version"], 1);
        let entries = manifest["fixtures"].as_array().unwrap();
        let names: Vec<&str> = entries
            .iter()
            .map(|entry| entry["file"].as_str().unwrap())
            .collect();
        let compiled_names: Vec<&str> = COMPILED_FIXTURES.iter().map(|(name, _)| *name).collect();
        assert_eq!(names, compiled_names);

        for ((name, source), entry) in COMPILED_FIXTURES.iter().zip(entries) {
            assert_eq!(entry["file"], *name);
            let value: serde_json::Value = serde_json::from_str(source).unwrap();
            assert_eq!(value["schema_version"], 1);
            match entry["kind"].as_str().unwrap() {
                "projection" => {
                    let fixture = projection_fixture(source);
                    assert_eq!(fixture.profile, "workspace");
                    assert_eq!(fixture.source_boot, fixture.facts.source_boot);
                    assert_json(
                        project(
                            &fixture.facts,
                            &fixture.query,
                            &formatter(&fixture.time_labels),
                        ),
                        &fixture.expected,
                    );
                }
                "adapter" => {
                    let fixture = adapter_fixture(source);
                    assert_eq!(fixture.source_boot, fixture.canonical.event.source_boot);
                    let time = formatter(&fixture.time_labels);
                    if let Some(expected) = fixture.expected_workspace {
                        assert_json(
                            WorkspaceProfileAdapter::adapt(&fixture.canonical, &time).unwrap(),
                            &expected,
                        );
                    }
                    if let Some(expected) = fixture.expected_activity {
                        assert_json(
                            ActivityProfileAdapter::adapt(&fixture.canonical, &time).unwrap(),
                            &expected,
                        );
                    }
                }
                other => panic!("unsupported fixture kind: {other} ({name})"),
            }
        }
    }
}
