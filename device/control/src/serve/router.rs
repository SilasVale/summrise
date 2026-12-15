//! The hub entry's control router: the 32 rows of [`CONTROL_ROUTES`], each dispatched to its
//! handler, with **no** auth/CSRF/ingress layer of its own.
//!
//! The hub entry wraps this router behind its operator-assertion gate, its CSRF/origin rule and
//! its one `entry_route` ingress row per dispatched request; every handler then reads the
//! verified principal extension ([`ControlCaller`](super::state::ControlCaller)) the gate
//! inserted. Mounting the router directly in a test (with an `Extension<VerifiedPrincipal>` on
//! each request) exercises exactly the handler layer; mounting it without the extension answers
//! `401 unauthorized` from the extractor. `POST /devices` is deliberately not here: it is
//! [`crate::preauth::router`], mounted outside the assertion gate.

use axum::routing::{delete, get, post};
use axum::Router;

use super::handlers::{access, enrollment, fleet, members, mesh, mint, tools, workspace};
use super::routes::CONTROL_ROUTES;
use super::state::ControlState;

/// The one method router for a table row's stable id. Every `CONTROL_ROUTES` row must have an
/// arm here; a matrix test drives every row through [`router`] and fails on an unmounted id.
fn handler_router(id: &'static str) -> axum::routing::MethodRouter<ControlState> {
    match id {
        "enroll.create" => post(enrollment::enroll),
        "enroll.status" => get(enrollment::enroll_status),
        "mesh.status" => get(mesh::mesh_status),
        "fleet.mesh" => get(mesh::fleet_mesh),
        "fleet.list" => get(fleet::list_devices),
        "fleet.rename" => post(fleet::rename_device),
        "fleet.connections.list" => get(fleet::list_connections),
        "fleet.connections.save" => post(fleet::save_connection),
        "fleet.connections.remove" => delete(fleet::remove_connection),
        "fleet.remove" => delete(fleet::remove_device),
        "tools.list" => get(tools::tool_catalogue),
        "grants.create" => post(access::create_grant),
        "tokens.list" => get(access::list_tokens),
        "tokens.create" => post(access::create_token),
        "tokens.revoke" => delete(access::revoke_token),
        "tokens.rotate" => post(access::rotate_token),
        "workspace.read" => get(workspace::read_workspace),
        "workspace.policy" => post(workspace::set_workspace_policy),
        "workspace.grants" => post(workspace::grant_workspace_device),
        "workspace.grant.revoke" => post(workspace::revoke_workspace_device),
        "workspace.services" => post(workspace::grant_workspace_service),
        "workspace.services.revoke" => post(workspace::revoke_workspace_service),
        "workspace.shares" => post(workspace::share_workspace_service),
        "workspace.shares.revoke" => post(workspace::revoke_workspace_share),
        "workspace.mesh.read" => get(workspace::read_workspace_mesh),
        "workspace.mesh.set" => post(workspace::set_workspace_mesh),
        "workspace.mesh.clear" => delete(workspace::clear_workspace_mesh),
        "members.list" => get(members::list_members),
        "members.join_codes" => post(members::issue_member_join_code),
        "members.role" => post(members::set_member_role),
        "members.remove" => post(members::remove_member),
        "assertion.mint" => post(mint::mint_assertion),
        other => panic!("CONTROL_ROUTES row {other} has no handler; the table and router drifted"),
    }
}

/// Build the control router over one state: one route per distinct path, methods merged, no
/// layers. Auth is the extractor in each handler; CSRF/origin and the ingress row belong to the
/// hub entry that wraps this router.
pub fn router(state: ControlState) -> Router {
    let mut grouped: Vec<(&'static str, axum::routing::MethodRouter<ControlState>)> = Vec::new();
    for row in CONTROL_ROUTES {
        let methods = handler_router(row.id);
        if let Some((_, existing)) = grouped.iter_mut().find(|(path, _)| *path == row.path) {
            let current = std::mem::take(existing);
            *existing = current.merge(methods);
        } else {
            grouped.push((row.path, methods));
        }
    }
    let mut router: Router<ControlState> = Router::new();
    for (path, methods) in grouped {
        router = router.route(path, methods);
    }
    router.with_state(state)
}
