//! B1 forward lifecycle audit: a closed-set, eight-key row for `events.jsonl`.
//!
//! Every key is present on every row; an absent value is `null`, never a missing key and never a
//! guessed string. The row says WHICH class of change was observed, never a fabricated cause: the
//! sentence a human reads stays in `ForwardState.last_error` and in the owner-only `forwards.json`.
//!
//! This module has no dependency on the executor. Keeping the schema and the emission decision here
//! means a test can prove the closed sets and the one-row-per-change rule without a reactor, a rule
//! table or a bound port.

use serde::{Deserialize, Deserializer, Serialize, Serializer};
use serde_json::{json, Value};

/// The six lifecycle events. A reader learns one spelling per observed change, never free text.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EventKind {
    Started,
    Healthy,
    Restarted,
    Degraded,
    Failed,
    Stopped,
}

impl EventKind {
    #[cfg(test)]
    pub const ALL: [Self; 6] = [
        Self::Started,
        Self::Healthy,
        Self::Restarted,
        Self::Degraded,
        Self::Failed,
        Self::Stopped,
    ];

    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Started => "forward.started",
            Self::Healthy => "forward.healthy",
            Self::Restarted => "forward.restarted",
            Self::Degraded => "forward.degraded",
            Self::Failed => "forward.failed",
            Self::Stopped => "forward.stopped",
        }
    }
}

/// The four health values, identical to the wire's `ForwardHealth` but owned here so the audit row
/// does not depend on the capability's state struct.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Health {
    #[default]
    Starting,
    Healthy,
    Degraded,
    Failed,
}

impl Health {
    #[cfg(test)]
    pub const ALL: [Self; 4] = [Self::Starting, Self::Healthy, Self::Degraded, Self::Failed];

    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Starting => "starting",
            Self::Healthy => "healthy",
            Self::Degraded => "degraded",
            Self::Failed => "failed",
        }
    }
}

/// The twelve observed reasons. `none` means no failure; `policy` is an observed allowlist refusal
/// (never a stand-in for unknown); `unspecified` is ONLY an unknown/future value read from a file.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ReasonKind {
    #[default]
    None,
    Bind,
    ProbeTcp,
    ProbeHttp,
    Transport,
    Auth,
    HostKey,
    Timeout,
    Exhausted,
    Cancelled,
    Policy,
    Unspecified,
}

impl ReasonKind {
    #[cfg(test)]
    pub const ALL: [Self; 12] = [
        Self::None,
        Self::Bind,
        Self::ProbeTcp,
        Self::ProbeHttp,
        Self::Transport,
        Self::Auth,
        Self::HostKey,
        Self::Timeout,
        Self::Exhausted,
        Self::Cancelled,
        Self::Policy,
        Self::Unspecified,
    ];

    pub const fn as_str(self) -> &'static str {
        match self {
            Self::None => "none",
            Self::Bind => "bind",
            Self::ProbeTcp => "probe_tcp",
            Self::ProbeHttp => "probe_http",
            Self::Transport => "transport",
            Self::Auth => "auth",
            Self::HostKey => "host_key",
            Self::Timeout => "timeout",
            Self::Exhausted => "exhausted",
            Self::Cancelled => "cancelled",
            Self::Policy => "policy",
            Self::Unspecified => "unspecified",
        }
    }
}

/// Lossy by design: an unknown or future reason collapses to `unspecified`, exactly the pattern the
/// update audit uses. `policy` is a real observed value and is never produced by this fallback.
impl<'de> Deserialize<'de> for ReasonKind {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let name = String::deserialize(deserializer)?;
        Ok(match name.as_str() {
            "none" => Self::None,
            "bind" => Self::Bind,
            "probe_tcp" => Self::ProbeTcp,
            "probe_http" => Self::ProbeHttp,
            "transport" => Self::Transport,
            "auth" => Self::Auth,
            "host_key" => Self::HostKey,
            "timeout" => Self::Timeout,
            "exhausted" => Self::Exhausted,
            "cancelled" => Self::Cancelled,
            "policy" => Self::Policy,
            _ => Self::Unspecified,
        })
    }
}

impl Serialize for ReasonKind {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(self.as_str())
    }
}

/// One eight-key row. All keys are present; `run_id` is always null because boot/loop events have
/// no call context. There is no `via`, `target`, `auth`, `host_key`, `path`, `expect` or `last_error`:
/// a queryable log must not carry an operator's SSH identity or a credential's location.
pub struct ForwardEvent<'a> {
    pub kind: EventKind,
    pub ts_ms: u64,
    pub rule: &'a str,
    pub listen: &'a str,
    pub health: Health,
    pub restarts: u64,
    pub reason: ReasonKind,
}

impl ForwardEvent<'_> {
    pub fn to_value(&self) -> Value {
        json!({
            "event": self.kind.as_str(),
            "ts_ms": self.ts_ms,
            "rule": self.rule,
            "listen": self.listen,
            "health": self.health.as_str(),
            "restarts": self.restarts,
            "reason_kind": self.reason.as_str(),
            "run_id": Value::Null,
        })
    }
}

/// The typed result of ONE probe half. A bool would lose which half failed and force the audit to
/// guess a reason; this carries the observed class instead.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ProbeVerdict {
    pub ok: bool,
    pub reason: ReasonKind,
}

impl ProbeVerdict {
    pub fn success() -> Self {
        Self {
            ok: true,
            reason: ReasonKind::None,
        }
    }

    pub fn failure(reason: ReasonKind) -> Self {
        Self { ok: false, reason }
    }

    /// The carried-listener half has no SSH identity of its own: a failed tcp stream is
    /// `probe_tcp`, a failed http status/body is `probe_http`.
    pub fn carried(ok: bool, is_http: bool) -> Self {
        if ok {
            Self::success()
        } else {
            Self::failure(if is_http {
                ReasonKind::ProbeHttp
            } else {
                ReasonKind::ProbeTcp
            })
        }
    }
}

/// The one-row-per-change gate. A polling loop observes the same `(event, health, restarts)` tuple
/// on every tick; only a NEW tuple earns a line. `restarted` is distinguished by its `restarts`
/// count, so two restarts are two rows even when the health returns to `starting`.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct EmissionGate {
    last: Option<(EventKind, Health, u64)>,
}

impl EmissionGate {
    pub fn should_emit(&mut self, kind: EventKind, health: Health, restarts: u64) -> bool {
        let key = (kind, health, restarts);
        if self.last == Some(key) {
            return false;
        }
        self.last = Some(key);
        true
    }

    pub fn forget(&mut self) {
        self.last = None;
    }
}

/// Cancellation precedence: a cancellation observed in the same generation as a failure wins, and
/// the failure is suppressed so no `failed`/`cancelled` row is ever written. A single cancellation
/// is exactly one `stopped`/`cancelled` row; every other kind is dropped when `cancelled` is true.
pub fn resolve(
    kind: EventKind,
    reason: ReasonKind,
    cancelled: bool,
) -> Option<(EventKind, ReasonKind)> {
    if cancelled {
        return (kind == EventKind::Stopped).then_some((EventKind::Stopped, ReasonKind::Cancelled));
    }
    Some((kind, reason))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn closed_sets_have_the_prescribed_spellings() {
        assert_eq!(
            EventKind::ALL.map(EventKind::as_str),
            [
                "forward.started",
                "forward.healthy",
                "forward.restarted",
                "forward.degraded",
                "forward.failed",
                "forward.stopped",
            ]
        );
        assert_eq!(
            Health::ALL.map(Health::as_str),
            ["starting", "healthy", "degraded", "failed"]
        );
        assert_eq!(
            ReasonKind::ALL.map(ReasonKind::as_str),
            [
                "none",
                "bind",
                "probe_tcp",
                "probe_http",
                "transport",
                "auth",
                "host_key",
                "timeout",
                "exhausted",
                "cancelled",
                "policy",
                "unspecified",
            ]
        );
        assert_eq!(
            ReasonKind::ALL.len(),
            12,
            "rev2 added policy as the 12th reason"
        );
    }

    #[test]
    fn a_row_has_exactly_eight_keys_with_a_null_run_id() {
        let row = ForwardEvent {
            kind: EventKind::Restarted,
            ts_ms: 1234,
            rule: "work-tunnel",
            listen: "127.0.0.1:7738",
            health: Health::Starting,
            restarts: 2,
            reason: ReasonKind::Exhausted,
        }
        .to_value();
        let object = row.as_object().expect("the row is an object");
        assert_eq!(object.len(), 8, "eight keys, all present: {row}");
        for key in [
            "event",
            "ts_ms",
            "rule",
            "listen",
            "health",
            "restarts",
            "reason_kind",
            "run_id",
        ] {
            assert!(object.contains_key(key), "key {key} is always present");
        }
        assert!(
            row["run_id"].is_null(),
            "boot/loop events invent no call context"
        );
        assert_eq!(row["event"], "forward.restarted");
        assert_eq!(row["health"], "starting");
        assert_eq!(row["reason_kind"], "exhausted");
        assert_eq!(row["restarts"], 2);
        for secret in [
            "auth",
            "host_key",
            "password",
            "target",
            "path",
            "expect",
            "last_error",
            "via",
        ] {
            assert!(
                !object.contains_key(secret),
                "no {secret} may reach the log"
            );
        }
    }

    #[test]
    fn unknown_reason_collapses_to_unspecified_but_policy_is_observed() {
        let parsed: ReasonKind = serde_json::from_str("\"a_future_reason\"").unwrap();
        assert_eq!(parsed, ReasonKind::Unspecified);
        let parsed: ReasonKind = serde_json::from_str("\"policy\"").unwrap();
        assert_eq!(
            parsed,
            ReasonKind::Policy,
            "policy is never a stand-in for unknown"
        );
        assert_eq!(parsed.as_str(), "policy");
        let parsed: ReasonKind = serde_json::from_str("\"cancelled\"").unwrap();
        assert_eq!(parsed, ReasonKind::Cancelled);
    }

    #[test]
    fn one_row_per_change_and_no_duplicate_on_a_poll() {
        let mut gate = EmissionGate::default();
        assert!(gate.should_emit(EventKind::Started, Health::Starting, 0));
        // A supervisor polls every interval; the same observed tuple must not write again.
        assert!(!gate.should_emit(EventKind::Started, Health::Starting, 0));
        assert!(!gate.should_emit(EventKind::Started, Health::Starting, 0));
        assert!(gate.should_emit(EventKind::Healthy, Health::Healthy, 0));
        assert!(!gate.should_emit(EventKind::Healthy, Health::Healthy, 0));
        assert!(gate.should_emit(EventKind::Restarted, Health::Starting, 1));
        assert!(
            gate.should_emit(EventKind::Restarted, Health::Starting, 2),
            "a new generation earns its own row"
        );
    }

    #[test]
    fn a_cancellation_suppresses_a_failure_and_yields_one_stopped_row() {
        // A failure and a cancellation observed in the same generation: the cancellation wins.
        assert_eq!(
            resolve(EventKind::Failed, ReasonKind::Exhausted, true),
            None
        );
        assert_eq!(
            resolve(EventKind::Stopped, ReasonKind::None, true),
            Some((EventKind::Stopped, ReasonKind::Cancelled))
        );
        // Without a cancellation the failure is emitted with its own observed reason.
        assert_eq!(
            resolve(EventKind::Failed, ReasonKind::Exhausted, false),
            Some((EventKind::Failed, ReasonKind::Exhausted))
        );
        // A stopped row never carries a non-cancel reason when cancellation is observed.
        assert_eq!(resolve(EventKind::Healthy, ReasonKind::None, true), None);
    }
}
