//! The operator identity every authenticated route extracts: [`OperatorSession`].
//!
//! The console keeps no browser session: the one identity it believes is the
//! [`EntryPrincipal`] the entry dispatch verified and inserted into the request it runs
//! in-process. No header, cookie or route can produce that extension; the console's remaining
//! operator rows (`/installer*`) take [`OperatorSession`]. The device channel and its
//! device-token check retired with S5 P4, so this is the only identity this crate reads.

use std::net::SocketAddr;

use axum::extract::{ConnectInfo, MatchedPath};

use crate::workspace::PrincipalId;

use super::{ApiError, AppState};

/// The identity an entry handler verified, inserted into the request it runs.
///
/// It is insertable only by the entry that verified the assertion - a header, cookie or route can
/// never produce it - and it is the one operator identity [`crate::http`] believes: the console
/// keeps no browser session to rank before it. The field stays crate-private; the entry verifies
/// and inserts it in-process, and `testing::entry_principal` is the test seam.
#[derive(Clone, Debug)]
pub struct EntryPrincipal {
    /// The member it claimed to be.
    pub(crate) principal: PrincipalId,
}

impl EntryPrincipal {
    /// The member the entry verified and inserted.
    pub fn principal(&self) -> PrincipalId {
        self.principal
    }
}

/// An operator request, as an extractor: every route that takes this argument is authenticated
/// before its body is read. The one identity is the entry principal extension.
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
        if state.identity_from(parts.extensions.get::<EntryPrincipal>()) {
            return Ok(OperatorSession);
        }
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

#[cfg(test)]
mod tests {
    use axum::body::Body;
    use axum::http::{header, Request, StatusCode};
    use tower::ServiceExt;

    use super::EntryPrincipal;
    use crate::workspace::PrincipalId;

    /// The entry extension is the only operator identity; a header, a bearer or a legacy cookie
    /// never is. The console keeps no session to fall back to.
    #[tokio::test]
    async fn the_entry_extension_is_the_only_identity() {
        let console = crate::http::test_support::real_console();
        let app = console.inner.clone();
        let entry = EntryPrincipal {
            principal: PrincipalId::OWNER,
        };
        assert!(
            app.identity_from(Some(&entry)),
            "the entry principal is an identity"
        );
        assert_eq!(
            entry.principal(),
            PrincipalId::OWNER,
            "the principal names the member the entry verified"
        );
        assert!(
            !app.identity_from(None),
            "without the entry principal nothing is an identity"
        );

        // A header/cookie/bearer alone is never an identity: the surviving operator route refuses
        // an anonymous request and records the refusal.
        let request = Request::builder()
            .method("GET")
            .uri("/installer")
            .header("x-forwarded-user", "operator@example.com")
            .header(
                "cf-access-jwt-assertion",
                "eyJhbGciOiJSUzI1NiJ9.eyJlbWFpbCI6ImV2aWxAZXhhbXBsZS5jb20ifQ.x",
            )
            .header(header::AUTHORIZATION, format!("Bearer {}", "ab".repeat(32)))
            .body(Body::empty())
            .expect("a request");
        let response = console
            .router()
            .oneshot(request)
            .await
            .expect("the router answers");
        assert_eq!(
            response.status(),
            StatusCode::UNAUTHORIZED,
            "no header or bearer makes an operator"
        );
    }

    /// The in-process entry principal the entry dispatch would insert opens the route.
    #[tokio::test]
    async fn the_entry_principal_opens_the_installer_route() {
        let console = crate::http::test_support::real_console();
        let mut request = Request::builder()
            .method("GET")
            .uri("/installer")
            .body(Body::empty())
            .expect("a request");
        request.extensions_mut().insert(EntryPrincipal {
            principal: PrincipalId::OWNER,
        });
        let response = console
            .router()
            .oneshot(request)
            .await
            .expect("the router answers");
        assert_eq!(
            response.status(),
            StatusCode::OK,
            "the entry principal is an operator"
        );
    }
}
