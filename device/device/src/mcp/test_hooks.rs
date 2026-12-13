//! Test-only instrumentation for the single-pass authorize invariant.

// How many times the one decision function was called on this thread. Test-only instrumentation
// for the single-pass invariant: the count is asserted, never read by production code. A
// thread-local keeps one test's count out of another's (the test runtime is current-thread, so a
// call and its assertion share one).
thread_local! {
    static AUTHORIZE_CALLS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// Start counting from zero for this thread.
pub(crate) fn reset_authorize_calls() {
    AUTHORIZE_CALLS.with(|calls| calls.set(0));
}

/// The authorize calls since the last reset on this thread.
pub(crate) fn authorize_calls() -> usize {
    AUTHORIZE_CALLS.with(std::cell::Cell::get)
}

pub(super) fn record_authorize_call() {
    AUTHORIZE_CALLS.with(|calls| calls.set(calls.get() + 1));
}
