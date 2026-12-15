//! The identity resolution behind every authenticated request: who is asking, from an entry
//! principal or a session (bearer token or page cookie).
//!
//! Split from `http.rs` as the identity half of one `impl Inner`: the operator and session
//! lookups, and the device-token check the registration route makes. `http/writers.rs` is the
//! audit half of the same impl.

use axum::http::HeaderMap;

use super::operator::Operator;
use super::session::{cookie_session, hash_of};
use super::{lock, Inner};
use crate::auth::{bearer_secret, constant_time_eq, Session};

impl Inner {
    /// The operator behind this request: the entry's verified principal first, then a live session.
    pub(super) fn operator_from(
        &self,
        headers: &HeaderMap,
        entry: Option<&crate::entry::EntryPrincipal>,
    ) -> Option<Operator> {
        self.identity_from(headers, entry)
    }

    /// The one identity read: an entry principal the entry dispatch verified, then a session.
    ///
    /// A header is never an identity here. A session exists only because an explicit credential
    /// was presented to `/auth` or `/join`; the entry principal exists only because the entry
    /// verified a signed assertion.
    pub(crate) fn identity_from(
        &self,
        headers: &HeaderMap,
        entry: Option<&crate::entry::EntryPrincipal>,
    ) -> Option<Operator> {
        if let Some(entry) = entry {
            return Some(Operator {
                email: entry.email.clone(),
                via: "entry",
                role: entry.role,
                principal: entry.principal,
            });
        }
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
