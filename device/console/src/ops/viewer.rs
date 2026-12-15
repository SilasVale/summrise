//! The ops door's two identities: the audit actor and the viewer's grant set.

use crate::config::OpsPolicy;
use crate::http::Operator;

/// The authenticated principal behind an ops request, as the audit attributes it.
///
/// It is the server-derived [`crate::http::Operator::label`] vocabulary (`entry`, `session`),
/// already bounded to 128 characters by that method. It is carried apart from [`Viewer`] because an
/// audit actor must never be client free text.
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

    pub(crate) fn can(&self, grant: &str) -> bool {
        self.grants.iter().any(|g| g == grant)
    }

    /// Redaction is a server default, never a client toggle. `ops:view` is the only grant that
    /// lifts it, and asking for `full` without that grant keeps it on.
    pub(crate) fn redacted(&self) -> bool {
        !self.can(Self::VIEW) || self.can(Self::REDACTED)
    }
}
