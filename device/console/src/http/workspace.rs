//! The workspace routes: the trust profile, its mesh record, device grants, the service ACL,
//! cross-workspace shares, the peer door, and the P3 principals (members and joins).
//!
//! Split from `http.rs` (second cut) as one contiguous cluster: the handlers below were the
//! contiguous block between the token list and token creation, sharing the `admin_principal` /
//! `require_admin` / `require_operator` guards and the workspace views. The router in `http.rs`
//! still owns every path registration; this module owns only the handler bodies and their wire
//! shapes. Its reach into the parent is read-only plus the shared seams every operator route
//! uses: `AppState` and its workspace lock, the `OperatorSession` gate, `ApiError`, the audit
//! facts a refusal records, and the token lookup the peer door authenticates with. The three
//! guards are `pub(super)` because token creation, grant signing, the terminal stream and the
//! MCP door ask them from the parent module.
//!
//! Its cuts so far: the peer door (`workspace/peer.rs`), the profile, mesh record and the shared
//! guards and views (`workspace/core.rs`), and the P3 principals (`workspace/members.rs`). Their
//! handlers are re-exported here, so the router keeps reading `workspace::<handler>`.

use axum::extract::State;
use axum::Json;
use serde::Deserialize;
use summrise_protocol::ServiceName;

use crate::workspace::{PolicyError, Principal, WorkspaceId, WS_DEVICE_DENIED};

use super::{audit_device_id, lock, ApiError, AppState, OperatorSession};

#[cfg(test)]
use super::{live_token, TokenRefusal};
#[cfg(test)]
use crate::hex;
#[cfg(test)]
use crate::workspace::{PrincipalId, Role, Workspace};
#[cfg(test)]
use axum::http::{header, HeaderMap, StatusCode};

#[cfg(test)]
pub(super) use self::core::require_admin;
pub(super) use self::core::{
    admin_principal, clear_workspace_mesh, read_workspace, read_workspace_mesh, require_operator,
    set_workspace_mesh, set_workspace_policy,
};
use self::core::{workspace_view, WorkspaceView, MAX_WORKSPACE_GRANTS};

/// The workspace profile, mesh record and the shared guards and views: `http/workspace/core.rs`.
mod core;

pub(super) use self::members::{
    issue_member_join_code, join_workspace, list_members, remove_member, set_member_role,
};

/// The P3 principals (members and joins) and their wire shapes: `http/workspace/members.rs`.
mod members;

pub(super) use self::peer::resolve_peer;

/// The peer door (`/peer/resolve`): the caller extractor, the resolve handler and its route
/// grant: `http/workspace/peer.rs`.
mod peer;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct GrantDevice {
    device_id: String,
}

/// `POST /workspace/grants`: an admin records an explicit grant for one device of this workspace.
/// Under `strict` that grant is what admits the device; under `open` it changes nothing yet.
pub(super) async fn grant_workspace_device(
    State(app): State<AppState>,
    session: OperatorSession,
    Json(request): Json<GrantDevice>,
) -> Result<Json<WorkspaceView>, ApiError> {
    let principal = admin_principal(&app, &session).await?;
    // Strict: canonical lowercase 32-byte hex is the only form the audit may record.
    let Some(device_id) = audit_device_id(&request.device_id) else {
        return Err(app
            .deny(None, ApiError::bad_request("invalid_device_id"))
            .await);
    };
    // Only a device this workspace owns can be granted: a foreign id is refused with a bare wire
    // code and no device content.
    if let Err(error) = app.device_for(&principal, &device_id, WS_DEVICE_DENIED) {
        return Err(app.deny(Some(&device_id), error).await);
    }
    let _write = app.workspace_write.lock().await;
    let mut workspace = app.workspace();
    if workspace.granted.len() >= MAX_WORKSPACE_GRANTS && !workspace.has_grant(&device_id) {
        return Err(app
            .deny(
                Some(&device_id),
                ApiError::bad_request("grant_limit_reached"),
            )
            .await);
    }
    match workspace
        .grant_device(&principal, &device_id, &app.data, (app.now)(), &app.audit)
        .await
    {
        Ok(_) => {
            *lock(&app.workspace) = workspace.clone();
            Ok(Json(workspace_view(&workspace)))
        }
        Err(PolicyError::NotAdmin) => Err(app
            .deny(None, ApiError::forbidden("workspace_policy_denied"))
            .await),
        Err(PolicyError::Persist(source)) => {
            eprintln!("summrise-console: the workspace grant was not persisted: {source}");
            Err(app
                .deny(None, ApiError::internal_code("workspace_persist_failed"))
                .await)
        }
    }
}

/// The most service ACL rows one workspace may record.
const MAX_WORKSPACE_SERVICE_GRANTS: usize = 64;

/// The most cross-workspace shares one workspace may record.
const MAX_WORKSPACE_SHARES: usize = 32;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct ServiceAclRequest {
    device_id: String,
    service: String,
}

/// The one validated `(device, service)` pair a service-ACL write names.
///
/// The device must be this workspace's own row - a foreign id is refused with a bare wire code
/// and no device content - and the service is the protocol's validated name, so an ACL row can
/// never hold a traversal-shaped or unbounded string.
async fn service_acl_target(
    app: &AppState,
    principal: &Principal,
    request: &ServiceAclRequest,
) -> Result<(String, ServiceName), ApiError> {
    let Some(device_id) = audit_device_id(&request.device_id) else {
        return Err(app
            .deny(None, ApiError::bad_request("invalid_device_id"))
            .await);
    };
    let Ok(service) = ServiceName::parse(&request.service) else {
        return Err(app
            .deny(None, ApiError::bad_request("invalid_service"))
            .await);
    };
    if let Err(error) = app.device_for(principal, &device_id, WS_DEVICE_DENIED) {
        return Err(app.deny(Some(&device_id), error).await);
    }
    Ok((device_id, service))
}

/// `POST /workspace/services`: an admin narrows the same-workspace default with one ACL row.
/// Under `strict` exactly the recorded services are callable; under `open` the row changes nothing
/// yet and is kept for the profile that will read it.
pub(super) async fn grant_workspace_service(
    State(app): State<AppState>,
    session: OperatorSession,
    Json(request): Json<ServiceAclRequest>,
) -> Result<Json<WorkspaceView>, ApiError> {
    let principal = admin_principal(&app, &session).await?;
    let (device_id, service) = service_acl_target(&app, &principal, &request).await?;
    let _write = app.workspace_write.lock().await;
    let mut workspace = app.workspace();
    if workspace.service_grants.len() >= MAX_WORKSPACE_SERVICE_GRANTS
        && !workspace.has_service_grant(&device_id, service.as_str())
    {
        return Err(app
            .deny(
                Some(&device_id),
                ApiError::bad_request("grant_limit_reached"),
            )
            .await);
    }
    match workspace
        .grant_service(
            &principal,
            &device_id,
            service.as_str(),
            &app.data,
            (app.now)(),
            &app.audit,
        )
        .await
    {
        Ok(_) => {
            *lock(&app.workspace) = workspace.clone();
            Ok(Json(workspace_view(&workspace)))
        }
        Err(PolicyError::NotAdmin) => Err(app
            .deny(None, ApiError::forbidden("workspace_policy_denied"))
            .await),
        Err(PolicyError::Persist(source)) => {
            eprintln!("summrise-console: the service grant was not persisted: {source}");
            Err(app
                .deny(None, ApiError::internal_code("workspace_persist_failed"))
                .await)
        }
    }
}

/// `POST /workspace/services/revoke`: an admin removes one ACL row. The epoch is not bumped: the
/// decision reads the ACL on every call, so the next call already sees the removal.
pub(super) async fn revoke_workspace_service(
    State(app): State<AppState>,
    session: OperatorSession,
    Json(request): Json<ServiceAclRequest>,
) -> Result<Json<WorkspaceView>, ApiError> {
    let principal = admin_principal(&app, &session).await?;
    let (device_id, service) = service_acl_target(&app, &principal, &request).await?;
    let _write = app.workspace_write.lock().await;
    let mut workspace = app.workspace();
    match workspace
        .revoke_service(
            &principal,
            &device_id,
            service.as_str(),
            &app.data,
            (app.now)(),
            &app.audit,
        )
        .await
    {
        Ok(_) => {
            *lock(&app.workspace) = workspace.clone();
            Ok(Json(workspace_view(&workspace)))
        }
        Err(PolicyError::NotAdmin) => Err(app
            .deny(None, ApiError::forbidden("workspace_policy_denied"))
            .await),
        Err(PolicyError::Persist(source)) => {
            eprintln!("summrise-console: the service grant was not persisted: {source}");
            Err(app
                .deny(None, ApiError::internal_code("workspace_persist_failed"))
                .await)
        }
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct ShareRequest {
    peer: String,
    device_id: String,
    service: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct ShareRevokeRequest {
    id: String,
}

/// The peer workspace a share names: a canonical id that is not this workspace.
fn share_peer(app: &AppState, value: &str) -> Result<WorkspaceId, ApiError> {
    match WorkspaceId::from_hex(value) {
        Some(peer) if peer != app.workspace_id() => Ok(peer),
        // A malformed id and a share to oneself are the same refusal: neither names a peer.
        _ => Err(ApiError::bad_request("invalid_peer")),
    }
}

/// `POST /workspace/shares`: an admin records one explicit cross-workspace share. It is the only
/// way a foreign workspace is admitted, and it admits exactly one service.
pub(super) async fn share_workspace_service(
    State(app): State<AppState>,
    session: OperatorSession,
    Json(request): Json<ShareRequest>,
) -> Result<Json<WorkspaceView>, ApiError> {
    let principal = admin_principal(&app, &session).await?;
    let peer = match share_peer(&app, &request.peer) {
        Ok(peer) => peer,
        Err(error) => return Err(app.deny(None, error).await),
    };
    let (device_id, service) = service_acl_target(
        &app,
        &principal,
        &ServiceAclRequest {
            device_id: request.device_id,
            service: request.service,
        },
    )
    .await?;
    let _write = app.workspace_write.lock().await;
    let mut workspace = app.workspace();
    let already = workspace.shares.iter().any(|share| {
        share.peer == peer && share.device_id == device_id && share.service == service.as_str()
    });
    if workspace.shares.len() >= MAX_WORKSPACE_SHARES && !already {
        return Err(app
            .deny(
                Some(&device_id),
                ApiError::bad_request("share_limit_reached"),
            )
            .await);
    }
    match workspace
        .share_service(
            &principal,
            peer,
            &device_id,
            service.as_str(),
            &app.data,
            (app.now)(),
            &app.audit,
        )
        .await
    {
        Ok(_) => {
            *lock(&app.workspace) = workspace.clone();
            Ok(Json(workspace_view(&workspace)))
        }
        Err(PolicyError::NotAdmin) => Err(app
            .deny(None, ApiError::forbidden("workspace_policy_denied"))
            .await),
        Err(PolicyError::Persist(source)) => {
            eprintln!("summrise-console: the share was not persisted: {source}");
            Err(app
                .deny(None, ApiError::internal_code("workspace_persist_failed"))
                .await)
        }
    }
}

/// `POST /workspace/shares/revoke`: an admin revokes one share by its opaque id.
pub(super) async fn revoke_workspace_share(
    State(app): State<AppState>,
    session: OperatorSession,
    Json(request): Json<ShareRevokeRequest>,
) -> Result<Json<WorkspaceView>, ApiError> {
    let principal = admin_principal(&app, &session).await?;
    if request.id.len() != 16
        || !request
            .id
            .bytes()
            .all(|byte| byte.is_ascii_digit() || matches!(byte, b'a'..=b'f'))
    {
        return Err(app
            .deny(None, ApiError::bad_request("invalid_share_id"))
            .await);
    }
    let _write = app.workspace_write.lock().await;
    let mut workspace = app.workspace();
    match workspace
        .revoke_share(&principal, &request.id, &app.data, (app.now)(), &app.audit)
        .await
    {
        Ok(_) => {
            *lock(&app.workspace) = workspace.clone();
            Ok(Json(workspace_view(&workspace)))
        }
        Err(PolicyError::NotAdmin) => Err(app
            .deny(None, ApiError::forbidden("workspace_policy_denied"))
            .await),
        Err(PolicyError::Persist(source)) => {
            eprintln!("summrise-console: the share was not persisted: {source}");
            Err(app
                .deny(None, ApiError::internal_code("workspace_persist_failed"))
                .await)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::workspace;
    use super::*;

    use axum::http::HeaderValue;

    use crate::auth::Session;

    use super::super::middleware::not_found;
    use super::super::session::hash_of;

    /// The workspace write guard is a role AND a workspace check, driven through the real guard
    /// and the real audit: a member or operator of this workspace and an admin of another are all
    /// refused `workspace_policy_denied`, and each refusal is a `denied` audit row.
    #[tokio::test]
    async fn a_non_admin_workspace_write_is_refused_and_audited() {
        let console = super::super::ops_http_tests::real_console();
        let app = console.inner.clone();
        let here = app.workspace_id();

        assert!(
            workspace::require_admin(&app, &Principal::admin(here))
                .await
                .is_ok(),
            "this workspace's admin may write"
        );

        for principal in [
            Principal::member(here),
            Principal::operator(here),
            Principal::admin(Workspace::fixture(0x22).id),
            Principal::operator(Workspace::fixture(0x22).id),
        ] {
            let refusal = workspace::require_admin(&app, &principal)
                .await
                .expect_err("only this workspace's admin may write");
            assert_eq!(refusal.code, "workspace_policy_denied");
            assert_eq!(refusal.status, StatusCode::FORBIDDEN);
        }

        let rows = app.audit.newest(4).await;
        assert_eq!(rows.len(), 4, "one denied row per refusal: {rows:?}");
        for row in rows {
            assert_eq!(row["kind"], "denied");
            assert_eq!(row["detail"], "workspace_policy_denied");
        }
    }

    /// The service guard is the lower rung: an operator may call, a member may not, and a foreign
    /// operator is refused by workspace first. Its refusal is audited like the admin guard's.
    #[tokio::test]
    async fn an_operator_calls_services_but_a_member_is_refused_and_audited() {
        let console = super::super::ops_http_tests::real_console();
        let app = console.inner.clone();
        let here = app.workspace_id();

        for principal in [Principal::operator(here), Principal::admin(here)] {
            assert!(
                workspace::require_operator(&app, &principal).await.is_ok(),
                "{principal:?} may call"
            );
        }
        for principal in [
            Principal::member(here),
            Principal::operator(Workspace::fixture(0x22).id),
        ] {
            let refusal = workspace::require_operator(&app, &principal)
                .await
                .expect_err("a member and a foreign operator may not call");
            assert_eq!(refusal.code, "operator_required");
            assert_eq!(refusal.status, StatusCode::FORBIDDEN);
        }

        let rows = app.audit.newest(2).await;
        assert_eq!(rows.len(), 2, "one denied row per refusal: {rows:?}");
        for row in rows {
            assert_eq!(row["kind"], "denied");
            assert_eq!(row["detail"], "operator_required");
        }
    }

    /// A token's role claim is its ceiling at the MCP door: a member token is refused with its own
    /// detail, while operator, admin and legacy (no claim) tokens are admitted as before.
    #[tokio::test]
    async fn a_member_token_cannot_call_a_service_but_operator_and_legacy_tokens_can() {
        use crate::tokens::{Draft, TokenScope};

        let console = super::super::ops_http_tests::real_console();
        let app = console.inner.clone();
        let here = app.workspace_id();
        let mint = |role: Option<Role>| {
            let draft = Draft {
                name: "door".to_owned(),
                scope: TokenScope::Device("ab".repeat(32)),
                tools: vec!["files.read".to_owned()],
                advertised_tools: std::collections::BTreeSet::new(),
                allow_destructive: false,
                expires_in_s: None,
                grant_epoch: None,
                role,
            };
            lock(&app.tokens)
                .create_for(draft, |_| true, 1_000, &here)
                .expect("a token is minted")
                .1
        };

        let member = mint(Some(Role::Member));
        assert!(
            matches!(
                live_token(&app, &member),
                Err(TokenRefusal::Unauthenticated("member_api_token"))
            ),
            "a member token may not call a service"
        );

        for secret in [
            mint(Some(Role::Operator)),
            mint(Some(Role::Admin)),
            mint(None),
        ] {
            assert!(
                live_token(&app, &secret).is_ok(),
                "an operator, admin or legacy token calls"
            );
        }
    }

    /// A session's stored role is what its verified principal carries: no route can widen it.
    #[tokio::test]
    async fn a_session_role_reaches_the_principal() {
        let console = super::super::ops_http_tests::real_console();
        let app = console.inner.clone();
        let here = app.workspace_id();
        let secret = [0x5a; 32];
        let headers: HeaderMap = [(
            header::AUTHORIZATION,
            HeaderValue::from_str(&format!("Bearer {}", hex::encode(&secret)))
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

    /// **A TYPED PATH LANDS ON THE PAGE IT NAMES; AN API PATH STAYS A 404** (the hundred-and-forty-fourth list). Measured
    /// live 2026-11-12: `GET /activity` answered 404 with an empty body, because this console routes in the hash.
    #[tokio::test]
    async fn a_typed_path_lands_on_its_page_and_an_api_path_stays_a_404() {
        use axum::http::{StatusCode, Uri};

        let typed = not_found(Uri::from_static("/activity")).await;
        assert_eq!(typed.status(), StatusCode::SEE_OTHER);
        assert_eq!(typed.headers().get("location").unwrap(), "/#activity");

        // A nested destination keeps its whole path; nothing is guessed away.
        let nested = not_found(Uri::from_static("/device/abc")).await;
        assert_eq!(nested.headers().get("location").unwrap(), "/#device/abc");

        // The API, the transport and files keep the honest answer.
        for path in [
            "/api/nope",
            "/mcp",
            "/fleet/x/y",
            "/files/a.png",
            "/activity/shot/d/1",
        ] {
            let answer = not_found(Uri::from_static(path)).await;
            assert_eq!(answer.status(), StatusCode::NOT_FOUND, "{path}");
        }
    }
}
