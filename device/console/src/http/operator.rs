//! The operator identities every authenticated route extracts: who is asking
//! ([`Operator`]) and the authenticated session ([`OperatorSession`]).
//!
//! Split from `http.rs` as the contiguous extractor block: the identity types, the one label
//! derivation the audit uses, and the `FromRequestParts` implementation that authenticates before
//! a handler's body is read. The C1 mint's `MintCaller` extractor moved with the assertion-mint
//! route to `summrise-control` (C3b of C5b M3b); the console's remaining routes take
//! [`OperatorSession`].

use std::net::SocketAddr;

use axum::extract::{ConnectInfo, MatchedPath};

use super::{ApiError, AppState};

/// Who the console believes is asking: a session, or an entry identity.
pub(crate) struct Operator {
    /// The verified email, when the entry assertion named one.
    pub(super) email: Option<String>,
    /// `"entry"` or `"session"`, for the probe and the audit.
    pub(crate) via: &'static str,
}

/// An operator session, as an extractor: every route that takes this argument is authenticated
/// before its body is read.
pub(crate) struct OperatorSession;

#[axum::async_trait]
impl axum::extract::FromRequestParts<AppState> for OperatorSession {
    type Rejection = ApiError;

    async fn from_request_parts(
        parts: &mut axum::http::request::Parts,
        state: &AppState,
    ) -> Result<Self, Self::Rejection> {
        // The peer address is what a refusal is attributed to. Axum's connect-info service inserts
        // it; a request cannot carry it in its headers.
        let peer = parts
            .extensions
            .get::<ConnectInfo<SocketAddr>>()
            .map(|ConnectInfo(address)| address.ip());
        match state.operator_from(
            &parts.headers,
            parts.extensions.get::<crate::entry::EntryPrincipal>(),
        ) {
            Some(_operator) => Ok(OperatorSession),
            None => {
                let route = parts
                    .extensions
                    .get::<MatchedPath>()
                    .map(|matched| matched.as_str().to_owned());
                Err(state
                    .refuse_attributed(
                        &parts.headers,
                        route.as_deref().unwrap_or("unknown"),
                        peer,
                        None,
                        ApiError::unauthorized(),
                        "unauthorized",
                    )
                    .await)
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use axum::http::HeaderMap;

    use crate::workspace::PrincipalId;

    /// The entry extension is believed before a session; a bare header never is.
    /// (Moved from `entry.rs` when C4 deleted the unary entry arms; the identity read is the same.)
    #[tokio::test]
    async fn the_entry_extension_is_believed_before_a_session() {
        let console = crate::http::test_support::real_console();
        let app = console.inner.clone();
        let entry = crate::entry::EntryPrincipal {
            email: None,
            principal: PrincipalId::OWNER,
        };
        let headers = HeaderMap::new();
        let operator = app.identity_from(&headers, Some(&entry));
        assert_eq!(operator.expect("the entry is an identity").via, "entry");
        // A header alone is never an identity: an edge-supplied login is not a credential.
        let mut headers = HeaderMap::new();
        headers.insert("x-forwarded-user", "someone".parse().unwrap());
        let operator = app.identity_from(&headers, None);
        assert!(operator.is_none(), "a header never makes an operator");
        // An entry identity is an identity before any session.
        assert_eq!(
            app.identity_from(&headers, Some(&entry))
                .expect("the entry still wins")
                .via,
            "entry"
        );
    }
}
