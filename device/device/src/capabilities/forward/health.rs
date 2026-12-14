//! The forward row types: the live executor state, the health reason set, the
//! health/wire views, the supervisor's per-rule bookkeeping, and the registry
//! struct itself.
//!
//! Extracted from `forward.rs`; the parent re-exports the public and
//! crate-visible names, so `forward::ForwardState`, `forward::ForwardRegistry`
//! and the rest keep their paths and behavior.

use super::*;

/// What one rule's executor is doing, as `forward.list` and the console's machine page report it.
///
/// **NOT THE PANEL.** This line said "as the panel and `forward.list` report it" and the panel has
/// never drawn a rule: `panel.rs` does not mention `forward` except in one sentence about reaching a
/// console over a tunnel. The claim was written when the row was designed and stayed after the
/// build chose otherwise, which is the kind of sentence that makes the next reader look for a
/// surface that is not there. The console's Machine tab carries the rows now, in `ForwardRules.tsx`.
///
/// Every field says what was OBSERVED, not what was hoped: `listening` is bind() having returned,
/// `since_ms` is when that happened, and `last_error` is the sentence the last failure produced.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
pub struct ForwardState {
    /// The rule's name.
    pub name: String,
    /// The address this rule binds.
    pub listen: String,
    /// The address `via` dials.
    pub target: String,
    /// The connection that carries it.
    pub via: String,
    /// Whether the listener is bound right now.
    pub listening: bool,
    /// When the current run of `listening` began, in Unix milliseconds.
    pub since_ms: Option<u64>,
    /// The last failure's sentence; cleared by the next success.
    pub last_error: Option<String>,
    /// How many bind attempts the ladder has made.
    pub attempts: u64,
    /// How many connections this executor has CARRIED — both directions ended without an error —
    /// since it started. It is not the number that arrived: a connection that was accepted and
    /// refused is a log line (D6), not a count, or the field means "arrived" while its name and the
    /// panel read "worked".
    pub connections: u64,
}

/// The closed set of reasons a rule's health observation carries on `forward.list`.
///
/// **A POLICY GATE IS NOT A DIAL.** An allowlist refusal of the health endpoint is
/// `health_target_policy`; a refusal that came back from an actual dial keeps that dial's observed
/// class (`probe_tcp`, `auth`, `host_key`, `transport`, `timeout`, …). Collapsing both into one
/// generic word would make the wire say "failed" without saying whether a connection was ever
/// attempted — the gap that forced a second `state.get` read in the console.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum HealthReason {
    #[default]
    None,
    Policy,
    HealthTargetPolicy,
    ProbeTcp,
    ProbeHttp,
    Transport,
    Auth,
    HostKey,
    Timeout,
    Exhausted,
    Cancelled,
    Unspecified,
}

impl HealthReason {
    pub(crate) const fn as_str(self) -> &'static str {
        match self {
            Self::None => "none",
            Self::Policy => "policy",
            Self::HealthTargetPolicy => "health_target_policy",
            Self::ProbeTcp => "probe_tcp",
            Self::ProbeHttp => "probe_http",
            Self::Transport => "transport",
            Self::Auth => "auth",
            Self::HostKey => "host_key",
            Self::Timeout => "timeout",
            Self::Exhausted => "exhausted",
            Self::Cancelled => "cancelled",
            Self::Unspecified => "unspecified",
        }
    }
}

impl From<ReasonKind> for HealthReason {
    /// The observed dial class travels unchanged; only the audit-only `bind` maps to the policy
    /// word, because a bind refusal is an endpoint gate rather than a dial outcome.
    fn from(reason: ReasonKind) -> Self {
        match reason {
            ReasonKind::None => Self::None,
            ReasonKind::Bind | ReasonKind::Policy => Self::Policy,
            ReasonKind::ProbeTcp => Self::ProbeTcp,
            ReasonKind::ProbeHttp => Self::ProbeHttp,
            ReasonKind::Transport => Self::Transport,
            ReasonKind::Auth => Self::Auth,
            ReasonKind::HostKey => Self::HostKey,
            ReasonKind::Timeout => Self::Timeout,
            ReasonKind::Exhausted => Self::Exhausted,
            ReasonKind::Cancelled => Self::Cancelled,
            ReasonKind::Unspecified => Self::Unspecified,
        }
    }
}

/// Which endpoint a policy refusal gated, plus the sentence an operator reads. The typed half is
/// what the wire reports; the sentence stays in `last_error`/`blocked_reason`, never in `reason`.
pub(super) struct EndpointRefusal {
    pub(super) reason: HealthReason,
    pub(super) message: String,
}

/// The health facts one supervised row's `forward.list` entry carries. `None` means no probe
/// verdict was observed: a legacy rule, a gated row, or a boot that has not probed yet.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct ForwardHealthView {
    pub(crate) target: String,
    pub(crate) state: ForwardHealth,
    pub(crate) last_probe_ms: Option<u64>,
    pub(crate) reason: HealthReason,
}

/// The five additive facts beside the nine legacy keys. Keeping them out of `ForwardState` is
/// deliberate: `mcp.rs` constructs that struct exhaustively and checks its serialized keys against
/// both `forward_row` and the console's `ForwardRow`; the B2 facts are an additive wire layer.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct ForwardWireExtras {
    pub(crate) health: Option<ForwardHealthView>,
    pub(crate) restarts: u64,
    pub(crate) supervised: bool,
    pub(crate) blocked_reason: Option<String>,
}

/// The supervisor's in-memory view of one rule. It deliberately is NOT a `ForwardState` field:
/// phase A adds no wire row, no panel field and no state migration, so `forward.list` keeps the
/// exact shape the console already reads. A legacy rule has no entry here at all.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(super) struct SupervisionState {
    pub(super) health: ForwardHealth,
    pub(super) restarts: u64,
    pub(super) last_error: Option<String>,
    /// The observed class of the last verdict, and WHEN it was observed. `None` time means no
    /// probe ran (a policy gate is refused before any dial), so a gated row cannot claim a time.
    pub(super) reason: HealthReason,
    pub(super) last_probe_ms: Option<u64>,
    /// B1: the one-row-per-change gate. A poll observes the same tuple every interval; only a NEW
    /// `(event, health, restarts)` earns a line. A generation rebuild forgets the old tuple.
    pub(super) gate: EmissionGate,
}

/// One supervisor's identity in the registry. A cancelled token alone is not enough to discard a
/// verdict: a replacement inserts a NEW generation, so a probe that was in flight when the row was
/// rebuilt must not clear the new row's state or spend its restart budget (`monitor.rs`'s pattern).
#[derive(Clone)]
pub(super) struct SupervisorToken {
    pub(super) cancel: Cancel,
    pub(super) generation: u64,
}

/// The device's one forward registry: rules, their executors, and the listeners they own.
pub struct ForwardRegistry {
    pub(super) path: PathBuf,
    pub(super) events: PathBuf,
    pub(super) known_hosts: KnownHosts,
    pub(super) inner: Mutex<Inner>,
}
