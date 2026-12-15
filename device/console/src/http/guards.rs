//! The role guards still shared by the console's MCP door and terminal stream.
//!
//! The workspace/member write guards moved with their handlers to `summrise-control` (C3b of C5b
//! M3b). The console's two remaining role-checked routes — `POST /mcp` (S4/S5) and the terminal
//! stream (S3/S5) — still ask the same question: an operator or admin of this workspace may call
//! a device service, a member is authenticated but read-only. One guard, one audited refusal.

use crate::workspace::{Principal, WorkspaceId};

use super::{ApiError, AppState};

/// The service-call guard: a member may read the console but may not invoke a device service.
///
/// The spec gives an operator "may call the services it is granted"; the admin's extra power is
/// over members, tokens and policy, not over tools. The workspace line is the same one the admin
/// guard drew: a foreign principal gets no service either.
fn may_call_services(principal: &Principal, workspace: WorkspaceId) -> bool {
    principal.role.may_call_services() && principal.workspace == workspace
}

/// The service guard for one principal: an operator or admin of this workspace may call.
///
/// A member is authenticated but read-only, so the refusal is audited like the admin guard's: the
/// role, not the credential, is the fact a review needs.
pub(crate) async fn require_operator(
    app: &AppState,
    principal: &Principal,
) -> Result<(), ApiError> {
    if may_call_services(principal, app.workspace_id()) {
        return Ok(());
    }
    Err(app
        .deny(None, ApiError::forbidden("operator_required"))
        .await)
}

#[cfg(test)]
mod tests {
    use axum::http::StatusCode;

    use super::super::ops_http_tests::real_console;
    use super::require_operator;
    use crate::workspace::{Principal, Workspace};

    /// The service guard is the lower rung: an operator may call, a member may not, and a foreign
    /// operator is refused by workspace first. Its refusal is audited like the admin guard's.
    #[tokio::test]
    async fn an_operator_calls_services_but_a_member_is_refused_and_audited() {
        let console = real_console();
        let app = console.inner.clone();
        let here = app.workspace_id();

        for principal in [Principal::operator(here), Principal::admin(here)] {
            assert!(
                require_operator(&app, &principal).await.is_ok(),
                "{principal:?} may call"
            );
        }
        for principal in [
            Principal::member(here),
            Principal::operator(Workspace::fixture(0x22).id),
        ] {
            let refusal = require_operator(&app, &principal)
                .await
                .expect_err("a member and a foreign operator may not call");
            assert_eq!(refusal.code(), "operator_required");
            assert_eq!(refusal.status(), StatusCode::FORBIDDEN);
        }

        let rows = app.audit.newest(2).await;
        assert_eq!(rows.len(), 2, "one denied row per refusal: {rows:?}");
        for row in rows {
            assert_eq!(row["kind"], "denied");
            assert_eq!(row["detail"], "operator_required");
        }
    }
}
