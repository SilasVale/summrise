//! The test-only probe gate: a live probe hands a test a one-shot it must
//! answer with the verdict instead of dialing the listener.
//!
//! Extracted from `forward.rs`; the module is declared `#[cfg(test)]`, so it is
//! compiled out of the device build exactly as the items were.

use super::*;

/// Test-only gate for `probe_through_tunnel`: a live probe hands the test a one-shot it must answer
/// with the verdict instead of dialing the listener. This exists so the generation-guard test can
/// hold a verdict in flight while `reconcile` replaces the supervisor — the exact race a real
/// listener cannot schedule deterministically. Compiled out of the device build.
pub(super) static PROBE_GATE: std::sync::OnceLock<
    std::sync::Mutex<
        HashMap<String, tokio::sync::mpsc::UnboundedSender<tokio::sync::oneshot::Sender<bool>>>,
    >,
> = std::sync::OnceLock::new();

/// How long a gated test waits for its probe to reach the gate. The probe task cannot start
/// until the supervisor has installed its executor (and, on a loaded runner, been scheduled at
/// all), so this is a liveness guard with real margin over the 2 s health timeout - not a
/// latency assertion. At 2 s it lost the race under load (`Elapsed(())`, F14).
pub(super) const GATE_WAIT: Duration = Duration::from_secs(10);

/// Keyed by the rule's `listen`: tests run in parallel, so two gated supervisors must not steal
/// each other's verdicts.
pub(super) fn gated_probe(listen: &str) -> Option<tokio::sync::oneshot::Receiver<bool>> {
    let slot = PROBE_GATE.get_or_init(|| std::sync::Mutex::new(HashMap::new()));
    let sender = slot
        .lock()
        .unwrap_or_else(|poison| poison.into_inner())
        .get(listen)?
        .clone();
    let (verdict, receiver) = tokio::sync::oneshot::channel();
    sender.send(verdict).ok()?;
    Some(receiver)
}
