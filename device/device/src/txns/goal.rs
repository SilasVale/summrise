//! The session goal snapshot the registry reads from the terminal sessions lock.
//!
//! Split from `txns.rs` by cluster: a begin or an ending needs the goal a session has now,
//! and an ending keeps the start snapshot when the session is already gone.

use summrise_core::{Goal, Txn};

use crate::capabilities::terminal::{PtyRegistry, SessionId};

/// An owned presence-and-goal snapshot from one terminal sessions lock. The outer absence means
/// the session is gone; `Some(None)` means the registered session has no goal. Keeping the two
/// facts together prevents a concurrent close from being mistaken for a clear.
pub(crate) fn registered_goal(terminal: &PtyRegistry, id: &SessionId) -> Option<Option<Goal>> {
    let snapshot = terminal
        .list()
        .into_iter()
        .find(|session| &session.id == id)
        .map(|session| session.goal);
    #[cfg(test)]
    after_goal_presence_check();
    snapshot
}

/// Endings keep the start snapshot when the session is gone; a present session may report a clear.
pub(crate) fn goal_now(terminal: &PtyRegistry, txn: &Txn) -> Option<Goal> {
    let Some(id) = txn
        .session()
        .and_then(|session| SessionId::parse(session.as_str()))
    else {
        return txn.goal_at_start().cloned();
    };
    registered_goal(terminal, &id).unwrap_or_else(|| txn.goal_at_start().cloned())
}

#[cfg(test)]
thread_local! {
    pub(crate) static AFTER_GOAL_PRESENCE_CHECK: std::cell::RefCell<Option<Box<dyn FnOnce()>>> =
        const { std::cell::RefCell::new(None) };
}

#[cfg(test)]
fn after_goal_presence_check() {
    AFTER_GOAL_PRESENCE_CHECK.with(|hook| {
        let pause = hook.borrow_mut().take();
        if let Some(pause) = pause {
            pause();
        }
    });
}
