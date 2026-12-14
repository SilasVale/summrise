//! The panel call's refusal: the small error type its begin/end paths share.
//!
//! [`PanelCallError`] names why a panel call could not start or finish and renders each case as
//! the route's JSON refusal. The call itself stays in [`crate::http`] beside its journal pair; the
//! unwritable-audit refusal is [`crate::http::panel_not_audited`], shared with the other routes.

use super::*;

pub(super) enum PanelCallError {
    SessionMissing(String),
    Txn(summrise_core::TxnError),
    AuditUnwritable,
}

impl PanelCallError {
    pub(super) fn code(&self) -> &'static str {
        use summrise_core::TxnError;
        match self {
            Self::SessionMissing(_) => "unknown_session",
            Self::AuditUnwritable => "audit_unwritable",
            Self::Txn(error) => match error {
                TxnError::Unknown => "txn_unknown",
                TxnError::Ended => "txn_ended",
                TxnError::NotAuthor => "txn_not_author",
                TxnError::AlreadyOpen => "txn_already_open",
                TxnError::SessionRequired => "session_required",
                TxnError::SessionMismatch => "txn_session_mismatch",
                TxnError::ScopeMismatch => "txn_scope_mismatch",
                TxnError::TooManyOpen => "too_many_txns",
                TxnError::TooManyText => "arguments",
            },
        }
    }

    pub(super) fn response(self) -> Response {
        let code = self.code();
        match self {
            Self::AuditUnwritable => panel_not_audited(),
            Self::SessionMissing(id) => error_response(
                StatusCode::BAD_REQUEST,
                code,
                Some(terminal::PtyError::UnknownSession { id }.to_string()),
            ),
            Self::Txn(error) => error_response(
                if error == summrise_core::TxnError::TooManyOpen {
                    StatusCode::CONFLICT
                } else {
                    StatusCode::BAD_REQUEST
                },
                code,
                Some(error.to_string()),
            ),
        }
    }
}
