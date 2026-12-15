//! The control route table: the 32 rows and 28 paths the hub entry's control router serves,
//! with the stable ids the entry matrix and the console inventory use.
//!
//! This is metadata plus the auth class each row's handler enforces. The router
//! ([`super::router::router`]) is the thing that actually mounts each id's handler; the
//! matrix tests assert that the two never drift (every table row is mounted, every mounted
//! path is a table row, and the counts are 32 rows over 28 paths). `POST /devices` is the one
//! pre-auth row and lives in [`crate::preauth::routes`], not here.
//!
//! **Auth classes**: every row is behind the hub entry's operator-assertion gate; the class
//! below is the handler's own role rung on top of that verified principal:
//! - [`ControlAuth::Member`] — any verified member of the hosted workspace (reads, enrollment
//!   code minting, fleet naming/connections/removal, assertion minting);
//! - [`ControlAuth::Operator`] — operator or admin (`POST /grants`: a service call);
//! - [`ControlAuth::Admin`] — admin only (workspace policy/grants/services/shares/mesh,
//!   token create/rotate/revoke, member join codes/role/remove). A member or operator gets an
//!   audited `workspace_policy_denied`; an operator at `/grants` gets `operator_required`.

/// The role rung one control row's handler enforces.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ControlAuth {
    /// Any verified member of the hosted workspace.
    Member,
    /// Operator or admin (`require_operator`).
    Operator,
    /// Admin only (`require_admin`).
    Admin,
    /// Outside the assertion gate: the one pre-auth device bootstrap row (`preauth::router`).
    Enroll,
}

/// One control route row: its stable matrix id, method, path template and auth class.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ControlRoute {
    /// The stable id the entry matrix and audit name this row by.
    pub id: &'static str,
    /// The HTTP method, uppercase.
    pub method: &'static str,
    /// The path template, axum's `:param` spelling.
    pub path: &'static str,
    /// The handler's role rung on top of the entry-verified principal.
    pub auth: ControlAuth,
}

/// The 32 control rows over 28 paths: the M3b control surface the hub entry mounts in-process
/// behind its assertion/CSRF/ingress gate. `/peer/resolve` is deliberately absent (there is no
/// peer door at the hub: route issuance is in-process); `/fleet/:id/tools` is retired (S5);
/// the MCP doors, audit/journal/denials, installer and ops families belong to S4/S4b/C5e/S5.
pub const CONTROL_ROUTES: &[ControlRoute] = &[
    ControlRoute {
        id: "enroll.create",
        method: "POST",
        path: "/enroll",
        auth: ControlAuth::Member,
    },
    ControlRoute {
        id: "enroll.status",
        method: "GET",
        path: "/enroll/status",
        auth: ControlAuth::Member,
    },
    ControlRoute {
        id: "mesh.status",
        method: "GET",
        path: "/mesh",
        auth: ControlAuth::Member,
    },
    ControlRoute {
        id: "fleet.mesh",
        method: "GET",
        path: "/fleet/:id/mesh",
        auth: ControlAuth::Member,
    },
    ControlRoute {
        id: "fleet.list",
        method: "GET",
        path: "/fleet",
        auth: ControlAuth::Member,
    },
    ControlRoute {
        id: "fleet.rename",
        method: "POST",
        path: "/fleet/:id/name",
        auth: ControlAuth::Member,
    },
    ControlRoute {
        id: "fleet.connections.list",
        method: "GET",
        path: "/fleet/:id/connections",
        auth: ControlAuth::Member,
    },
    ControlRoute {
        id: "fleet.connections.save",
        method: "POST",
        path: "/fleet/:id/connections",
        auth: ControlAuth::Member,
    },
    ControlRoute {
        id: "fleet.connections.remove",
        method: "DELETE",
        path: "/fleet/:id/connections/:connection",
        auth: ControlAuth::Member,
    },
    ControlRoute {
        id: "fleet.remove",
        method: "DELETE",
        path: "/fleet/:id",
        auth: ControlAuth::Member,
    },
    ControlRoute {
        id: "tools.list",
        method: "GET",
        path: "/tools",
        auth: ControlAuth::Member,
    },
    ControlRoute {
        id: "grants.create",
        method: "POST",
        path: "/grants",
        auth: ControlAuth::Operator,
    },
    ControlRoute {
        id: "tokens.list",
        method: "GET",
        path: "/tokens",
        auth: ControlAuth::Member,
    },
    ControlRoute {
        id: "tokens.create",
        method: "POST",
        path: "/tokens",
        auth: ControlAuth::Admin,
    },
    ControlRoute {
        id: "tokens.revoke",
        method: "DELETE",
        path: "/tokens/:id",
        auth: ControlAuth::Admin,
    },
    ControlRoute {
        id: "tokens.rotate",
        method: "POST",
        path: "/tokens/:id/rotate",
        auth: ControlAuth::Admin,
    },
    ControlRoute {
        id: "workspace.read",
        method: "GET",
        path: "/workspace",
        auth: ControlAuth::Member,
    },
    ControlRoute {
        id: "workspace.policy",
        method: "POST",
        path: "/workspace/policy",
        auth: ControlAuth::Admin,
    },
    ControlRoute {
        id: "workspace.grants",
        method: "POST",
        path: "/workspace/grants",
        auth: ControlAuth::Admin,
    },
    ControlRoute {
        id: "workspace.grant.revoke",
        method: "POST",
        path: "/workspace/grants/revoke",
        auth: ControlAuth::Admin,
    },
    ControlRoute {
        id: "workspace.services",
        method: "POST",
        path: "/workspace/services",
        auth: ControlAuth::Admin,
    },
    ControlRoute {
        id: "workspace.services.revoke",
        method: "POST",
        path: "/workspace/services/revoke",
        auth: ControlAuth::Admin,
    },
    ControlRoute {
        id: "workspace.shares",
        method: "POST",
        path: "/workspace/shares",
        auth: ControlAuth::Admin,
    },
    ControlRoute {
        id: "workspace.shares.revoke",
        method: "POST",
        path: "/workspace/shares/revoke",
        auth: ControlAuth::Admin,
    },
    ControlRoute {
        id: "workspace.mesh.read",
        method: "GET",
        path: "/workspace/mesh",
        auth: ControlAuth::Member,
    },
    ControlRoute {
        id: "workspace.mesh.set",
        method: "POST",
        path: "/workspace/mesh",
        auth: ControlAuth::Admin,
    },
    ControlRoute {
        id: "workspace.mesh.clear",
        method: "DELETE",
        path: "/workspace/mesh",
        auth: ControlAuth::Admin,
    },
    ControlRoute {
        id: "members.list",
        method: "GET",
        path: "/members",
        auth: ControlAuth::Member,
    },
    ControlRoute {
        id: "members.join_codes",
        method: "POST",
        path: "/members/join-codes",
        auth: ControlAuth::Admin,
    },
    ControlRoute {
        id: "members.role",
        method: "POST",
        path: "/members/:id/role",
        auth: ControlAuth::Admin,
    },
    ControlRoute {
        id: "members.remove",
        method: "POST",
        path: "/members/:id/remove",
        auth: ControlAuth::Admin,
    },
    ControlRoute {
        id: "assertion.mint",
        method: "POST",
        path: "/principal/assertion",
        auth: ControlAuth::Member,
    },
];

impl ControlRoute {
    /// Whether this row's path carries a `:param` segment (`:id`/`:connection`).
    pub fn has_params(&self) -> bool {
        self.path.contains(':')
    }

    /// The auth class name as the matrix spells it.
    pub fn auth_name(&self) -> &'static str {
        match self.auth {
            ControlAuth::Member => "member",
            ControlAuth::Operator => "operator",
            ControlAuth::Admin => "admin",
            ControlAuth::Enroll => "enroll",
        }
    }
}

/// The distinct path templates in [`CONTROL_ROUTES`], in first-seen order (28 paths).
pub fn control_paths() -> Vec<&'static str> {
    let mut paths: Vec<&'static str> = Vec::new();
    for route in CONTROL_ROUTES {
        if !paths.contains(&route.path) {
            paths.push(route.path);
        }
    }
    paths
}

/// The row with this stable id, when the table holds it.
pub fn route_by_id(id: &str) -> Option<&'static ControlRoute> {
    CONTROL_ROUTES.iter().find(|route| route.id == id)
}
