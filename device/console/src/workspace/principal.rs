//! The verified identity a request carries and the role ladder: who the caller is, what its
//! role may do, and the one ownership check every server entry shares. Extracted from
//! `workspace.rs`; the opaque id types themselves live in `model`.

use super::{PrincipalId, WorkspaceId};

/// The verified identity a request carries, never taken from its body.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Principal {
    pub(crate) workspace: WorkspaceId,
    /// The principal's role in that workspace: only an admin may change its policy.
    pub(crate) role: Role,
    /// The member this session is: the owner for the operator session and every edge identity.
    pub(crate) principal: PrincipalId,
}

/// A principal's role in one workspace.
///
/// The variants are declared in least-privilege order and `Ord` follows that order, so a guard
/// asks `role >= Role::Operator` rather than listing the roles that pass. The names are the wire
/// names of the spec's model: `member` (visibility), `operator` (the services it is granted) and
/// `admin` (members, tokens, policy).
#[derive(
    Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, serde::Serialize, serde::Deserialize,
)]
#[serde(rename_all = "lowercase")]
pub(crate) enum Role {
    /// Visibility only: may read the console, never call a service.
    Member,
    /// May call the services it is granted; may not change members, tokens or policy.
    Operator,
    /// The only role that administers.
    Admin,
}

impl Role {
    /// The wire and storage name: the spec's lowercase word, never a Rust variant name.
    #[allow(dead_code)] // the unit tests are the first caller; a join flow will name roles too
    pub(crate) fn as_str(self) -> &'static str {
        match self {
            Role::Member => "member",
            Role::Operator => "operator",
            Role::Admin => "admin",
        }
    }

    /// Read a stored name. `None` is an unknown role, which every caller treats as a refusal.
    #[allow(dead_code)] // serde reads the file today; a join flow will parse a requested role
    pub(crate) fn parse(text: &str) -> Option<Self> {
        match text {
            "member" => Some(Role::Member),
            "operator" => Some(Role::Operator),
            "admin" => Some(Role::Admin),
            _ => None,
        }
    }

    /// Whether this role may invoke a device service.
    pub(crate) fn may_call_services(self) -> bool {
        self >= Role::Operator
    }

    /// Whether this role may change members, tokens or policy.
    pub(crate) fn may_administer(self) -> bool {
        self == Role::Admin
    }
}

impl Principal {
    /// The local operator session: the workspace's admin.
    pub(crate) fn admin(workspace: WorkspaceId) -> Self {
        Self {
            workspace,
            role: Role::Admin,
            principal: PrincipalId::OWNER,
        }
    }

    /// A joined principal with no admin rights.
    #[allow(dead_code)] // the policy tests are the only member today; a join flow is the next slice
    pub(crate) fn member(workspace: WorkspaceId) -> Self {
        Self {
            workspace,
            role: Role::Member,
            principal: PrincipalId::OWNER,
        }
    }

    /// A joined principal that may call services but not administer.
    #[allow(dead_code)] // a joined operator session is the next slice; the tests drive the guards
    pub(crate) fn operator(workspace: WorkspaceId) -> Self {
        Self {
            workspace,
            role: Role::Operator,
            principal: PrincipalId::OWNER,
        }
    }

    /// The audit `actor`: the verified credential class, never a request-supplied name.
    pub(crate) fn label(&self) -> &'static str {
        match self.role {
            Role::Admin => "session",
            Role::Operator => "operator",
            Role::Member => "member",
        }
    }
}

/// The one ownership check shared by every server entry.
pub(crate) fn owns(principal: &Principal, owner: &WorkspaceId) -> bool {
    principal.workspace == *owner
}

#[cfg(test)]
mod tests {
    use super::*;

    use crate::workspace::Workspace;

    #[test]
    fn two_fixture_workspaces_never_own_each_other() {
        let a = Workspace::fixture(1);
        let b = Workspace::fixture(2);
        assert_ne!(a.id, b.id, "different seeds make different workspaces");
        assert_eq!(Workspace::fixture(1).id, a.id, "a fixture is deterministic");

        assert!(owns(&Principal::admin(a.id), &a.id), "A owns A");
        assert!(owns(&Principal::admin(b.id), &b.id), "B owns B");
        assert!(!owns(&Principal::admin(a.id), &b.id), "A never owns B");
        assert!(!owns(&Principal::admin(b.id), &a.id), "B never owns A");
    }

    /// The role is a least-privilege ladder: it parses and serializes by its wire name, and the
    /// two predicates are the questions a guard asks of it.
    #[test]
    fn roles_parse_serialize_and_order_from_member_to_admin() {
        for role in [Role::Member, Role::Operator, Role::Admin] {
            assert_eq!(Role::parse(role.as_str()), Some(role), "{}", role.as_str());
            let json = serde_json::to_string(&role).expect("a role serializes");
            assert_eq!(json, format!("\"{}\"", role.as_str()));
            assert_eq!(
                serde_json::from_str::<Role>(&json).expect("a role parses"),
                role
            );
        }
        assert_eq!(Role::parse("root"), None, "an unknown name is no role");
        assert_eq!(Role::parse("Admin"), None, "the wire name is lowercase");

        assert!(!Role::Member.may_call_services(), "a member only sees");
        assert!(Role::Operator.may_call_services(), "an operator may call");
        assert!(Role::Admin.may_call_services(), "an admin may call too");
        assert!(
            !Role::Operator.may_administer(),
            "an operator does not administer"
        );
        assert!(Role::Admin.may_administer(), "only an admin administers");
        assert!(
            Role::Member < Role::Operator && Role::Operator < Role::Admin,
            "the declaration order is the ladder"
        );
    }

    /// The audit actor is the verified role, never a request-supplied name.
    #[test]
    fn a_principal_is_labelled_by_its_role() {
        let workspace = Workspace::fixture(1);
        assert_eq!(Principal::admin(workspace.id).label(), "session");
        assert_eq!(Principal::operator(workspace.id).label(), "operator");
        assert_eq!(Principal::member(workspace.id).label(), "member");
    }
}
