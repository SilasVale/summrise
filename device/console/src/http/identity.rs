//! The identity resolution behind every authenticated request: who is asking, from an Access
//! header, a trusted proxy, an entry principal or a session cookie.
//!
//! Split from `http.rs` as the identity half of one `impl Inner`: the operator and session
//! lookups, the Access report `/session` renders, and the device-token check the registration
//! route makes. `http/recording.rs` is the audit half of the same impl.

use std::net::IpAddr;

use axum::http::HeaderMap;

use super::operator::Operator;
use super::session::{cookie_session, hash_of, AccessReport};
use super::{lock, Inner};
use crate::auth::{bearer_secret, constant_time_eq, Session};
use crate::workspace::{PrincipalId, Role};

impl Inner {
    /// The operator behind this request, including the reverse proxy that may have let it in.
    ///
    /// Access is checked only when the operator configured it, and a token that does not verify falls
    /// through to the session check — the feature can let a request in, never let one skip a check.
    pub(super) fn operator_from(
        &self,
        headers: &HeaderMap,
        peer: Option<IpAddr>,
        entry: Option<&crate::entry::EntryPrincipal>,
    ) -> Option<Operator> {
        self.identity_from(headers, peer, entry).0
    }

    /// The operator, and the reason there is none when Access was the intended identity.
    ///
    /// One verification serves both callers: the routes only need `operator`, and `/session` needs
    /// the report so the sign-in page can say *why* it is asking for a token.
    pub(super) fn identity(&self, headers: &HeaderMap) -> (Option<Operator>, AccessReport) {
        self.identity_from(headers, None, None)
    }

    /// [`Inner::identity`] with the connection's peer address: the only shape that can honor
    /// `--trusted-proxy`, because a header is only as good as the address that sent it.
    pub(crate) fn identity_from(
        &self,
        headers: &HeaderMap,
        peer: Option<IpAddr>,
        entry: Option<&crate::entry::EntryPrincipal>,
    ) -> (Option<Operator>, AccessReport) {
        let header = crate::access::token_from_headers(headers).is_some();
        let mut report = AccessReport {
            configured: self.access.is_some(),
            header,
            error: None,
        };
        if let Some(access) = &self.access {
            if let Some(token) = crate::access::token_from_headers(headers) {
                match access.verify(token) {
                    Ok(claims) => {
                        return (
                            Some(Operator {
                                email: claims.email,
                                via: "access",
                                role: Role::Admin,
                                principal: PrincipalId::OWNER,
                            }),
                            report,
                        )
                    }
                    Err(error) => report.error = Some(error.to_string()),
                }
            }
        }
        // The entry's extension comes next: it is an identity this console's own entry handler
        // verified, never a header, and it never outranks Access.
        if let Some(entry) = entry {
            return (
                Some(Operator {
                    email: entry.email.clone(),
                    via: "entry",
                    role: entry.role,
                    principal: entry.principal,
                }),
                report,
            );
        }
        (self.session_operator_from(headers, peer), report)
    }

    /// The operator this request names: the reverse proxy's header first, then a live session.
    ///
    /// The proxy is checked first because a deployment that trusts one has already established the
    /// identity at the edge; a browser that also happens to hold a session cookie is the same person.
    pub(super) fn session_operator_from(
        &self,
        headers: &HeaderMap,
        peer: Option<IpAddr>,
    ) -> Option<Operator> {
        if let Some(operator) = self.proxy_operator(headers, peer) {
            return Some(operator);
        }
        // BOTH WAYS IN, ONE SESSION STORE. The header is what an API client presents; the cookie is
        // what the page has, because a page that has to hold its own token in JavaScript loses it on
        // every reload and asks the operator for a 64-character secret again.
        self.session_from(headers).map(|session| Operator {
            email: None,
            via: "session",
            role: session.role,
            principal: session.principal,
        })
    }

    /// The live session this request presents, from the bearer header or the cookie.
    ///
    /// The session carries its workspace and its role, so resolving it once is what lets a route
    /// ask a role question without a second lookup (and a second place to disagree).
    pub(super) fn session_from(&self, headers: &HeaderMap) -> Option<Session> {
        if let Some(presented) = bearer_secret(headers) {
            let now = (self.now)();
            let presented = hash_of(&presented);
            let sessions = lock(&self.sessions);
            if let Some(session) = sessions.iter().find(|session| {
                constant_time_eq(&presented, &session.token_hash) && now < session.expires_at_ms
            }) {
                return Some(session.clone());
            }
        }
        cookie_session(self, headers)
    }

    /// Whether this request presents the device token issued at registration.
    pub(super) fn device_authorized(&self, device_id: &str, headers: &HeaderMap) -> bool {
        let Some(token) = bearer_secret(headers) else {
            return false;
        };
        lock(&self.devices).verify_token_for(device_id, &token, &self.workspace_id())
    }
}
