//! The service's record in the state document: its liveness and the last start-up verdict.

use serde::{Deserialize, Serialize};

/// The service's liveness record.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Service {
    /// Where the service is in its own lifecycle.
    pub state: ServiceState,
    /// The process id at start-up.
    ///
    /// Diagnostic, not identity: Windows reuses pids, so a reader must not address the service by
    /// this number.
    pub pid: u32,
    /// RFC 3339 UTC timestamp of the current start; `core` owns no clock, so it is a string.
    pub started_at: String,
}

/// The service's lifecycle, as the state file records it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ServiceState {
    /// The process exists but is not serving yet.
    Starting,
    /// The service is serving.
    Running,
    /// The service is shutting down and no longer accepting work.
    Stopping,
    /// The service has shut down.
    Stopped,
}

/// The last start-up verdict: the device's own answer to "did boot go as expected?".
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct LastVerdict {
    /// RFC 3339 UTC timestamp of the verdict.
    pub ts: String,
    /// What happened, as a value the console can render without matching English.
    pub outcome: VerdictOutcome,
    /// One line a human can act on.
    pub detail: String,
}

/// What the last start-up concluded.
//
// `snake_case`, not `lowercase`: the schema's third value is `needs_attention`, and a single-token
// lower-casing would have written `needsattention`, which is not the document.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum VerdictOutcome {
    /// The device started with the binary it expected.
    Ok,
    /// The launcher had to restore the app binary from the baseline.
    Repaired,
    /// The device is up but something needs a human.
    NeedsAttention,
}
