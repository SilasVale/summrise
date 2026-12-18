//! The session facts `txn` reads: the live session a begin binds to, and the goal a receipt
//! compares at the end.

use summrise_core::txn::Txn;
use summrise_core::{may_operate_session, Goal, Holder, SessionRef};

use crate::capabilities::terminal::{PtyRegistry, SessionId};
use crate::mcp::ToolError;

use super::declined;

/// The session's goal now, so the receipt can say whether the umbrella changed under the work.
///
/// A session that is **gone** (closed after the transaction began) has no goal to read, and that is
/// not the same fact as "the goal was cleared while the session lived": reporting `null` there
/// would make a commit-after-close look like a clear. The snapshot the begin took is the honest
/// answer — the umbrella under which the work ran — so it is returned unchanged when the session
/// cannot answer.
pub(super) fn goal_now(terminal: &PtyRegistry, txn: &Txn) -> Option<Goal> {
    crate::txns::goal_now(terminal, txn)
}

/// The live session a `txn.begin {session}` binds to, or the refusal that says it is not live.
///
/// O9: a transaction on a session belongs to that session's holder. Another holder's session is
/// refused `session_not_owned` before any record is minted, so a foreign transaction can never be
/// opened under someone else's session (the Owner doors keep their local-session authority; they
/// do not reach a `page`/`token`/`grant`/`mesh` session either).
pub(super) fn live_session(
    terminal: &PtyRegistry,
    session: &SessionRef,
    by: &Holder,
) -> Result<SessionId, ToolError> {
    let Some(id) = SessionId::parse(session.as_str()) else {
        return Err(declined(
            "txn.begin",
            "unknown_session",
            "that session id is not one this device mints",
        ));
    };
    match terminal.holder_of(&id) {
        None => Err(declined(
            "txn.begin",
            "unknown_session",
            "that session is unknown or has been closed; if the machine restarted, its sessions \
             were reset — open a new session with `terminal.create`",
        )),
        Some(owner) if !may_operate_session(&owner, by) => Err(declined(
            "txn.begin",
            "session_not_owned",
            "that session belongs to another holder; only the caller that opened it may begin a \
             transaction on it — open your own session with `terminal.create`",
        )),
        Some(_) => Ok(id),
    }
}
