//! The transport-failure vocabulary the audit and journal reads share.
//!
//! Moved from the retired live-tool-catalogue module (`http/tools.rs`) when S5 P3 removed that
//! route: the audit/journal/pair readers still need one closed way to describe an unreadable
//! channel answer, and `LiveToolsError` was already that vocabulary.

use crate::http::transport::LinkRefusal;
use crate::http::{ApiError, AppState};

/// Why a live channel read produced no answer.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum LiveToolsError {
    /// No channel, a queue at its cap, or a channel that closed: nothing was read.
    Unavailable,
    /// The device took the frame and did not answer inside the console's bound.
    Timeout,
}

impl LiveToolsError {
    /// The audit/journal route's answer: 503 offline, 504 timeout, 500 malformed, each with a
    /// sentence. The offline sentence comes from the same [`LinkRefusal`] the channel uses, so the
    /// operator's read and a refused call never describe one silence two ways.
    pub(crate) fn refusal(self, app: &AppState, device_id: &str) -> ApiError {
        match self {
            LiveToolsError::Unavailable => {
                let now = (app.now)();
                LinkRefusal::from_state(app.link_state(device_id, now), now).into_api_error()
            }
            LiveToolsError::Timeout => ApiError::gateway_timeout("device timeout")
                .saying("the device did not answer; it may still be working, so try again"),
        }
    }
}
