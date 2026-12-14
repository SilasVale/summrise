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

/// The injected verdict source's sender: the supervisor asks for a verdict by sending it a
/// one-shot that it then awaits.
type VerdictSender = tokio::sync::mpsc::UnboundedSender<tokio::sync::oneshot::Sender<ProbeVerdict>>;

/// Test-only verdict source for the SUPERVISOR LOOP itself: a test hands the loop its probe
/// verdicts directly. Keyed by the rule's `listen`, like [`PROBE_GATE`], so two tests in one
/// process cannot steal each other's verdicts.
///
/// This exists because a test that waits for a real probe to reach a gate has no liveness
/// guarantee: the supervisor probes nothing while its executor is unbound, and the bind ladders
/// (21 s at startup, ~60 ms after a restart) are timing assumptions, not events. Driving the
/// verdicts makes the failure ladder, the restart budget and the terminal row facts the test
/// supplies one at a time. The real bind/rebind ladder is `tests/listener.rs`'s subject.
pub(super) static SUPERVISOR_VERDICTS: std::sync::OnceLock<Mutex<HashMap<String, VerdictSender>>> =
    std::sync::OnceLock::new();

/// One probe's verdict request from the injected source; `None` when no test installed one for
/// this `listen`, in which case the supervisor probes for real.
pub(super) fn injected_verdict(
    listen: &str,
) -> Option<tokio::sync::oneshot::Receiver<ProbeVerdict>> {
    let slot = SUPERVISOR_VERDICTS.get_or_init(|| Mutex::new(HashMap::new()));
    let sender = slot
        .lock()
        .unwrap_or_else(|poison| poison.into_inner())
        .get(listen)?
        .clone();
    let (verdict, receiver) = tokio::sync::oneshot::channel();
    sender.send(verdict).ok()?;
    Some(receiver)
}

/// Install one test's verdict source for `listen`; the returned guard removes it on drop, so a
/// panicking test cannot leave a key behind for another test that later uses the address.
pub(super) fn install_verdict_source(
    listen: &str,
) -> (
    tokio::sync::mpsc::UnboundedReceiver<tokio::sync::oneshot::Sender<ProbeVerdict>>,
    VerdictSourceGuard,
) {
    let (sender, receiver) = tokio::sync::mpsc::unbounded_channel();
    let slot = SUPERVISOR_VERDICTS.get_or_init(|| Mutex::new(HashMap::new()));
    let replaced = slot
        .lock()
        .unwrap_or_else(|poison| poison.into_inner())
        .insert(listen.to_owned(), sender);
    assert!(
        replaced.is_none(),
        "a fresh listen must not inherit another test's verdict source"
    );
    (receiver, VerdictSourceGuard(listen.to_owned()))
}

/// Removes the verdict source [`install_verdict_source`] installed, on drop.
pub(super) struct VerdictSourceGuard(String);

impl Drop for VerdictSourceGuard {
    fn drop(&mut self) {
        if let Some(slot) = SUPERVISOR_VERDICTS.get() {
            slot.lock()
                .unwrap_or_else(|poison| poison.into_inner())
                .remove(&self.0);
        }
    }
}
