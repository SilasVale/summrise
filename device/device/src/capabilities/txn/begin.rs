//! `txn.begin`: validate the purpose, bind the session, snapshot the goal and open the record.

use serde_json::json;
use summrise_core::txn::{Txn, TxnId};
use summrise_core::{Holder, SessionRef};

use crate::capabilities::terminal::{goal_json, holder_json, PtyError, PtyRegistry};
use crate::mcp::ToolError;
use crate::txns::{BeginError, TxnRegistry};

use super::{begin_refusal, goal_error, live_session, text_error, BeginArgs};

pub(super) fn begin(
    terminal: &PtyRegistry,
    txns: &TxnRegistry,
    by: &Holder,
    arguments: BeginArgs,
) -> Result<String, ToolError> {
    if arguments.goal.is_some() && arguments.session.is_none() {
        return Err(ToolError::Arguments(
            "txn.begin: a goal belongs to a session; a device-scope begin has no session goal to \
             write"
                .to_owned(),
        ));
    }
    // The purpose is validated before anything is written: a begin that is refused for its text
    // must not leave a goal behind. `Txn::open` is the one validator; this probe record is dropped.
    Txn::open(
        TxnId::new("txn-probe"),
        &arguments.purpose,
        by.clone(),
        None,
        0,
        None,
        None,
    )
    .map_err(|error| text_error("txn.begin", error))?;

    let now = crate::http::now_ms();
    let session = arguments.session.as_deref().map(SessionRef::new);
    let id = match &session {
        Some(session) => {
            let id = live_session(terminal, session, by)?;
            // Keep the preflight's refusal order, but reserve nothing here: admission is checked
            // again under the guard that also obtains the goal and inserts the record.
            if let Err(error) = txns.check_begin(by, Some(session)) {
                return Err(begin_refusal(txns, by, Some(session), error));
            }
            #[cfg(test)]
            after_begin_check();
            Some(id)
        }
        None => {
            if let Err(error) = txns.check_begin(by, None) {
                return Err(begin_refusal(txns, by, None, error));
            }
            None
        }
    };

    let txn = txns
        .begin_with_goal(
            by.clone(),
            &arguments.purpose,
            session.clone(),
            now,
            || match (&id, arguments.goal.as_deref()) {
                (Some(id), Some(text)) => terminal.set_goal(id, Some(text), by, now),
                (Some(id), None) => crate::txns::registered_goal(terminal, id).ok_or_else(|| {
                    PtyError::UnknownSession {
                        id: id.as_str().to_owned(),
                    }
                }),
                (None, _) => Ok(None),
            },
        )
        .map_err(|error| match error {
            BeginError::Txn(error) => begin_refusal(txns, by, session.as_ref(), error),
            BeginError::Goal(error) => goal_error("txn.begin", error),
        })?;
    Ok(json!({
        "txn": txn.id().as_str(),
        "started_at_ms": txn.started_at_ms(),
        "holder": holder_json(by),
        "goal_at_start": txn.goal_at_start().map(goal_json),
    })
    .to_string())
}

// A one-shot scheduling seam at the old check/write boundary; compiled out of shipped code.
#[cfg(test)]
thread_local! {
    pub(super) static AFTER_BEGIN_CHECK: std::cell::RefCell<Option<Box<dyn FnOnce()>>> =
        const { std::cell::RefCell::new(None) };
}

#[cfg(test)]
fn after_begin_check() {
    AFTER_BEGIN_CHECK.with(|hook| {
        let pause = hook.borrow_mut().take();
        if let Some(pause) = pause {
            pause();
        }
    });
}
