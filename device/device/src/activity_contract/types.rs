//! The Activity Contract V1 wire types.
//!
//! Closed enums, serializable DTOs and the display-time port. The parent
//! `activity_contract` module re-exports them, so every existing path is unchanged.

use serde::{Deserialize, Serialize};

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

    pub(super) fn as_str(self) -> &'static str {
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
    pub(super) fn add(&mut self, event: &WorkspaceEventV1) {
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
