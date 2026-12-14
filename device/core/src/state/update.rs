//! The update story the state document carries: where an update has reached, the last check and
//! its result, and the artifacts the supervisor rolled back.

use serde::{Deserialize, Serialize};

/// Where an update has reached.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Update {
    /// The phase the update is in.
    pub phase: UpdatePhase,
    /// The version the update last named.
    ///
    /// While an update is in flight it is the target; after a result it is the version that result
    /// applied, refused or rolled back from. `None` until the device records an update fact.
    ///
    /// The four `Option` fields (`to`, `outcome`, `lastResultAtMs`, `lastCheck`) tolerate absence on
    /// the wire: serde reads a missing `Option` as `None` (the latter three also say
    /// `#[serde(default)]` so the rule is explicit), which is what keeps a document written by an
    /// older build readable. Every non-`Option` field is refused when missing.
    pub to: Option<String>,
    /// What the last recorded update result said.
    ///
    /// The supervisor's swap answer when one was folded in, or `applied` for the version change a
    /// claimed start proves: the versioned handoff (`--install-version`/`--apply`) moves the
    /// pointer and writes no `swap.result.json`, so the start that first runs a different version is
    /// the record (`Store::record_version_change`). This is the terminal half of the update story:
    /// `phase` says what is in flight, `outcome` says how the last update ended. `#[serde(default)]`
    /// keeps a document written before the field existed readable instead of turning an upgrade into
    /// a schema error (I1).
    #[serde(default)]
    pub outcome: Option<UpdateOutcome>,
    /// The moment of the last recorded result.
    ///
    /// The `at_ms` of the `swap.result.json` this app folded in, or the boot moment of the version
    /// change it recorded from its own claimed start (the same value the restart journal carries).
    /// This is how the app records one result exactly once across restarts and the one-second
    /// reconciliation. `#[serde(default)]` makes it optional on the wire (I1).
    #[serde(default)]
    pub last_result_at_ms: Option<u64>,
    /// The last time this device checked for a release, and what asked it to.
    ///
    /// A scheduled check that fires while the machine sleeps never runs, so a machine can sit on an
    /// old release indefinitely. The start of the service and the console channel's return are what
    /// wake it; this field is the one piece of evidence that says the device did check, and why.
    /// `#[serde(default)]` keeps a document written before the field existed readable (I1).
    #[serde(default)]
    pub last_check: Option<UpdateCheck>,
}

/// One update check this device ran: when it started, and what asked for it.
///
/// This is deliberately one field in [`Update`]: a person asking "did it check when it woke?" reads
/// `lastCheck.atMs` and `lastCheck.trigger` together, and a document cannot record one without the
/// other.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct UpdateCheck {
    /// Millisecond Unix time the check started.
    pub at_ms: u64,
    /// What asked for the check.
    pub trigger: UpdateCheckTrigger,
}

/// What asked the device to look for a release.
///
/// Three, and no more: the schedule the operator configured, the service starting, and the console
/// channel coming back after the machine was asleep. A manual panel request is a schedule wake —
/// the same timer loop consumes it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum UpdateCheckTrigger {
    /// The service started (a boot, or a supervisor restart).
    Start,
    /// The console channel connected for the first time after a start, or after an absence longer
    /// than five minutes: the machine was asleep, not merely idle.
    Channel,
    /// The configured interval (or the panel's manual request) fired.
    Schedule,
}

impl UpdateCheckTrigger {
    /// The lowercase spelling the state document and the log line use.
    pub const fn as_str(self) -> &'static str {
        match self {
            UpdateCheckTrigger::Start => "start",
            UpdateCheckTrigger::Channel => "channel",
            UpdateCheckTrigger::Schedule => "schedule",
        }
    }
}

/// How the last swap ended, as the supervisor reported it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum UpdateOutcome {
    /// The supervisor installed the new release and proved it healthy.
    Applied,
    /// The new release could not serve; the previous generation is current again.
    RolledBack,
    /// The request or its staged pair was unusable; nothing was stopped.
    Refused,
}

/// The phases an update passes through; the launcher's swap is the last one.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum UpdatePhase {
    /// No update in flight.
    Idle,
    /// The new artifact is being fetched.
    Downloading,
    /// The artifact is verified and on disk at `<install>\summrise-device.new.exe`.
    Staged,
    /// The launcher has been asked to swap.
    Applying,
}

/// How many rolled-back artifacts the document remembers.
///
/// The cap is an operator's memory, not a release history: sixteen recent failures are enough to
/// protect a device from a loop, and a bounded document stays a document. The oldest entry is
/// evicted first.
pub const MAX_ROLLED_BACK: usize = 16;

/// One artifact the supervisor installed and rolled back on this device.
///
/// Keyed by digest, because that is what a rebuild changes: a fixed build with the same version and
/// a different digest is a different artifact and is allowed. `at_ms` is the supervisor's
/// `swap.result.json` time — when the rollback was answered, not when the app first read it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct RolledBackArtifact {
    /// Lower- or upper-hex SHA-256 of the artifact that failed.
    pub sha256: String,
    /// The version the failed artifact claimed, for the operator-facing refusal.
    pub version: String,
    /// Millisecond Unix time the supervisor wrote the rollback result.
    pub at_ms: u64,
}
