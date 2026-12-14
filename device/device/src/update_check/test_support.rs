//! Test-only support shared with other modules: a checker that counts probes and always succeeds.

use std::sync::Arc;

use summrise_core::State;

use crate::store::Store;

use super::checker::{Clock, Probe, ProbeFuture};
use super::UpdateChecker;

/// A checker for a test in another module: it counts probes and always succeeds.
#[cfg(test)]
pub(crate) fn test_checker(
    store: Store,
    probes: Arc<std::sync::atomic::AtomicUsize>,
) -> Arc<UpdateChecker> {
    use std::sync::atomic::Ordering;

    let clock: Clock = Arc::new(|| 1_000);
    let probe: Probe = Arc::new(move |_state: State| {
        probes.fetch_add(1, Ordering::SeqCst);
        Box::pin(async { Ok(()) }) as ProbeFuture
    });
    Arc::new(UpdateChecker::new(store, clock, probe))
}
