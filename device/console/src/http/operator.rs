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
use crate::workspace::{Principal, PrincipalId, Role};

/// Who the console believes is asking: a session, or an Access identity.
pub(crate) struct Operator {
    /// The verified email, when Access answered.
    pub(super) email: Option<String>,
    /// `"access"`, `"entry"`, `"proxy"` or `"session"`, for the probe and the audit.
    pub(crate) via: &'static str,
    /// The role the verified identity acts with: the session's stored role, or admin for the
    /// edge/proxy identities that are the operator itself.
    pub(crate) role: Role,
    /// The member behind the identity: a session's stored principal, or the owner for an edge
    /// identity that is the operator itself.
    pub(crate) principal: PrincipalId,
}

impl Operator {
    /// A bounded, server-derived label for the audit: who acted, never what the caller claimed.
    ///
    /// It is built from the verified identity alone (`via` and, for Access or the trusted proxy,
    /// the identity that edge asserted), so no request header or body can choose it. The bound
    /// keeps an overlong email or login from growing the audit line without limit.
    pub(crate) fn label(&self) -> String {
        const MAX_CHARS: usize = 128;
        let label = match (self.via, self.email.as_deref()) {
            ("access", Some(email)) => format!("access:{email}"),
            ("proxy", Some(login)) => format!("proxy:{login}"),
            ("access", None) => "access".to_owned(),
            ("proxy", None) => "proxy".to_owned(),
            ("entry", _) => "entry".to_owned(),
            _ => "session".to_owned(),
        };
        label.chars().take(MAX_CHARS).collect()
    }
}

/// An operator session, as an extractor: every route that takes this argument is authenticated
/// before its body is read.
pub(crate) struct OperatorSession {
    /// The verified principal behind the credential: the workspace it belongs to and the role it
    /// acts with. Authentication happened in the extractor; a route that needs more asks this.
    pub(crate) principal: Principal,
}

#[axum::async_trait]
impl axum::extract::FromRequestParts<AppState> for OperatorSession {
    type Rejection = ApiError;

    async fn from_request_parts(
        parts: &mut axum::http::request::Parts,
        state: &AppState,
    ) -> Result<Self, Self::Rejection> {
        // The peer address is what makes a proxy's claim believable. Axum's connect-info service
        // inserts it; a request cannot carry it in its headers, which is the whole point.
        let peer = parts
            .extensions
            .get::<ConnectInfo<SocketAddr>>()
            .map(|ConnectInfo(address)| address.ip());
        match state.operator_from(
            &parts.headers,
            peer,
            parts.extensions.get::<crate::entry::EntryPrincipal>(),
        ) {
            Some(operator) => Ok(OperatorSession {
                principal: Principal {
                    workspace: state.workspace_id(),
                    role: operator.role,
                    principal: operator.principal,
                },
            }),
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
    use axum::http::header;
    use axum::http::{HeaderMap, HeaderValue};

    use crate::auth::Session;
    use crate::http::lock;
    use crate::http::session::hash_of;
    use crate::workspace::{PrincipalId, Role};

    /// The entry extension is believed after Access and before a session; a bare header never is.
    /// (Moved from `entry.rs` when C4 deleted the unary entry arms; the identity read is the same.)
    #[tokio::test]
    async fn the_entry_extension_is_believed_after_access_and_before_a_session() {
        let console = crate::http::ops_http_tests::real_console();
        let app = console.inner.clone();
        let entry = crate::entry::EntryPrincipal {
            email: None,
            role: Role::Operator,
            principal: PrincipalId::OWNER,
        };
        let headers = HeaderMap::new();
        let (operator, _) = app.identity_from(&headers, None, Some(&entry));
        assert_eq!(operator.expect("the entry is an identity").via, "entry");
        // A header alone is not: the trusted-proxy list is empty, so x-forwarded-user means nothing.
        let mut headers = HeaderMap::new();
        headers.insert("x-forwarded-user", "someone".parse().unwrap());
        let (operator, _) = app.identity_from(&headers, None, None);
        assert!(operator.is_none(), "a header never makes an operator");
        // An entry identity outranks a session cookie (the brief's order: Access, entry, session).
        assert_eq!(
            app.identity_from(&headers, None, Some(&entry))
                .0
                .expect("the entry still wins")
                .via,
            "entry"
        );
    }

    /// A session's stored role is what its verified principal carries: no route can widen it.
    #[tokio::test]
    async fn a_session_role_reaches_the_principal() {
        let console = crate::http::ops_http_tests::real_console();
        let app = console.inner.clone();
        let here = app.workspace_id();
        let secret = [0x5a; 32];
        let headers: HeaderMap = [(
            header::AUTHORIZATION,
            HeaderValue::from_str(&format!("Bearer {}", crate::hex::encode(&secret)))
                .expect("a header value"),
        )]
        .into_iter()
        .collect();

        for role in [Role::Member, Role::Operator, Role::Admin] {
            {
                let mut sessions = lock(&app.sessions);
                sessions.clear();
                sessions.push(Session {
                    token_hash: hash_of(&secret),
                    expires_at_ms: 2_000,
                    csrf: [0; 32],
                    workspace: here,
                    role,
                    principal: PrincipalId::OWNER,
                });
            }
            assert_eq!(
                app.operator_from(&headers, None, None)
                    .expect("a session")
                    .role,
                role,
                "the session's role is the principal's role"
            );
        }
    }
}
