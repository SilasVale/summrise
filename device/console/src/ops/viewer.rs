//! The ops door's two identities: the audit actor and the viewer's grant set.

use axum::http::HeaderMap;

use crate::config::OpsPolicy;
use crate::http::Operator;

/// The authenticated principal behind an ops request, as the audit attributes it.
///
/// It is the server-derived [`crate::http::Operator::label`] vocabulary (`session`,
/// `access:<email>`, `proxy:<login>`), already bounded to 128 characters by that method. It is
/// carried apart from [`Viewer`] because a viewer's `id` may be asserted by a trusted proxy's
/// header (a migration path), while an audit actor must never be client free text.
#[derive(Clone, Debug, Default)]
pub(crate) struct Actor(pub(crate) Option<String>);

impl Actor {
    pub(crate) fn as_deref(&self) -> Option<&str> {
        self.0.as_deref()
    }
}

/// A viewer's grants. The default is deliberately the *narrowest* view: an anonymous caller gets
/// the redacted read only, and an authenticated operator gets what [`OpsPolicy`] allows.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Viewer {
    pub(crate) id: String,
    pub(crate) grants: Vec<String>,
}

impl Default for Viewer {
    fn default() -> Self {
        Self {
            id: "anonymous".to_owned(),
            grants: vec!["ops:view:redacted".to_owned()],
        }
    }
}

impl Viewer {
    pub(crate) const VIEW: &'static str = "ops:view";
    pub(crate) const REDACTED: &'static str = "ops:view:redacted";
    pub(crate) const TAKEOVER: &'static str = "ops:takeover";
    pub(crate) const HEARTBEAT: &'static str = "agent:heartbeat";

    /// The viewer an authenticated operator gets: a function of the principal and the server
    /// policy, never of a request header. The redacted read is always available; `view` adds the
    /// unredacted read and `takeover` the action grant.
    pub(crate) fn from_principal(operator: &Operator, policy: &OpsPolicy) -> Self {
        let mut grants = Vec::new();
        if policy.view {
            grants.push(Self::VIEW.to_owned());
        } else {
            grants.push(Self::REDACTED.to_owned());
        }
        if policy.takeover {
            grants.push(Self::TAKEOVER.to_owned());
        }
        Self {
            id: operator.label(),
            grants,
        }
    }

    /// Read the viewer id and comma/space separated grants from headers. This is a migration path
    /// only: the gate calls it solely for a peer that is the configured `--trusted-proxy`, which is
    /// expected to strip the client's copies. Without that flag these headers are inert, so a
    /// browser can no longer assert its own capabilities.
    pub(crate) fn from_headers(headers: &HeaderMap) -> Self {
        let id = headers
            .get("x-summrise-ops-viewer")
            .and_then(|v| v.to_str().ok())
            .unwrap_or("anonymous")
            .to_owned();
        let raw = headers
            .get("x-summrise-ops-capability")
            .and_then(|v| v.to_str().ok())
            .unwrap_or_default();
        let mut grants = Vec::new();
        for token in raw.split([',', ' ']) {
            let token = token.trim();
            if token.is_empty() {
                continue;
            }
            let canonical = match token {
                "view" | "ops:view" => Some(Self::VIEW),
                "view:redacted" | "ops:view:redacted" => Some(Self::REDACTED),
                "takeover" | "ops:takeover" => Some(Self::TAKEOVER),
                "agent:heartbeat" => Some(Self::HEARTBEAT),
                _ => None,
            };
            if let Some(canonical) = canonical {
                if !grants.iter().any(|g| g == canonical) {
                    grants.push(canonical.to_owned());
                }
            }
        }
        if grants.is_empty() {
            return Self {
                id,
                grants: vec![Self::REDACTED.to_owned()],
            };
        }
        Self { id, grants }
    }

    pub(crate) fn can(&self, grant: &str) -> bool {
        self.grants.iter().any(|g| g == grant)
    }

    /// Redaction is a server default, never a client toggle. `ops:view` is the only grant that
    /// lifts it, and asking for `full` without that grant keeps it on.
    pub(crate) fn redacted(&self) -> bool {
        !self.can(Self::VIEW) || self.can(Self::REDACTED)
    }
}
