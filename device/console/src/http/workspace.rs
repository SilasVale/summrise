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
//! Its cuts so far: the peer door (`workspace/peer.rs`), then the profile, mesh record and the
//! shared guards and views (`workspace/core.rs`). Their handlers are re-exported here, so the
//! router keeps reading `workspace::<handler>`.

use axum::extract::{Path, State};
use axum::http::{header, HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::Json;
use serde::{Deserialize, Serialize};
use summrise_protocol::ServiceName;

use crate::hex;
use crate::joins::{IssueError as JoinIssueError, RedeemError as JoinRedeemError};
use crate::workspace::{
    Member, MemberError, PolicyError, Principal, PrincipalId, Role, Workspace, WorkspaceId,
    WS_DEVICE_DENIED,
};

use super::{
    audit_device_id, broadcast_epoch, lock, new_session, secure_cookie, session_cookie,
    sign_in_origin_refused, ApiError, AppState, AuthResponse, OperatorSession,
};

#[cfg(test)]
use super::{live_token, TokenRefusal};

#[cfg(test)]
pub(super) use self::core::require_admin;
pub(super) use self::core::{
    admin_principal, clear_workspace_mesh, read_workspace, read_workspace_mesh, require_operator,
    set_workspace_mesh, set_workspace_policy,
};
use self::core::{workspace_view, WorkspaceView, MAX_WORKSPACE_GRANTS};

/// The workspace profile, mesh record and the shared guards and views: `http/workspace/core.rs`.
mod core;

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

/// The members list the page reads. Every field is server-derived: no request chooses a role.
#[derive(Serialize)]
pub(super) struct MemberView {
    principal: String,
    role: &'static str,
    joined_at_ms: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    label: Option<String>,
}

#[derive(Serialize)]
pub(super) struct MembersView {
    members: Vec<MemberView>,
    principals: usize,
}

fn members_view(workspace: &Workspace) -> MembersView {
    MembersView {
        principals: workspace.principal_count(),
        members: workspace
            .effective_members()
            .into_iter()
            .map(|member| MemberView {
                principal: member.principal.as_hex(),
                role: member.role.as_str(),
                joined_at_ms: member.joined_at_ms,
                label: member.label,
            })
            .collect(),
    }
}

/// The flag-off answer for a P3 route: as if it were never registered. Nothing is written.
async fn p3_disabled(app: &AppState) -> ApiError {
    app.deny(None, ApiError::not_found("not_found")).await
}

/// `POST /members/join-codes`: an admin mints a one-time code for a member or operator to join.
/// `admin` is refused: it stays the operator token's gift.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct IssueJoinCode {
    role: String,
}

pub(super) async fn issue_member_join_code(
    State(app): State<AppState>,
    session: OperatorSession,
    Json(request): Json<IssueJoinCode>,
) -> Result<Json<serde_json::Value>, ApiError> {
    if !app.p3_principals {
        return Err(p3_disabled(&app).await);
    }
    let principal = admin_principal(&app, &session).await?;
    let role = match request.role.as_str() {
        "member" => Role::Member,
        "operator" => Role::Operator,
        _ => return Err(app.deny(None, ApiError::bad_request("invalid_role")).await),
    };
    let issued = {
        let mut codes = lock(&app.joins);
        codes.issue((app.now)(), &principal.workspace, role)
    };
    let (code, expires_at_ms) = match issued {
        Ok(issued) => issued,
        Err(JoinIssueError::TooMany) => {
            return Err(app
                .deny(None, ApiError::too_many("join_code_limit_reached"))
                .await)
        }
        Err(JoinIssueError::Storage) => {
            return Err(app
                .deny(None, ApiError::internal_code("join_code_persist_failed"))
                .await)
        }
    };
    app.record(
        "workspace.join_code",
        None,
        StatusCode::OK,
        Some("join-code-issued"),
    )
    .await;
    Ok(Json(serde_json::json!({
        "code": code,
        "expires_at_ms": expires_at_ms,
    })))
}

/// `POST /join`: a bearer code, with no workspace and no prior session. It mints a fresh principal
/// id and one session at the role the code carried; the one audit row is written by `new_session`
/// with `via = join-code` and no principal id.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct JoinWorkspace {
    code: String,
}

pub(super) async fn join_workspace(
    State(app): State<AppState>,
    headers: HeaderMap,
    Json(request): Json<JoinWorkspace>,
) -> Result<Response, ApiError> {
    // CSRF-1 phase 2 (login CSRF): the same source check as `/auth`.
    if sign_in_origin_refused(&headers, app.allowed_origins.as_deref()) {
        return Err(app
            .refuse_as(
                None,
                ApiError::forbidden("csrf_origin_refused"),
                "sign_in_cross_origin",
            )
            .await);
    }
    if !app.p3_principals {
        return Err(p3_disabled(&app).await);
    }
    let workspace = app.workspace();
    let redeemed = {
        let mut codes = lock(&app.joins);
        codes.redeem(&request.code, (app.now)(), &workspace.id)
    };
    let role = match redeemed {
        Ok(role) => role,
        Err(JoinRedeemError::Denied(code)) => {
            return Err(app.deny(None, ApiError::bad_request(code)).await)
        }
        Err(JoinRedeemError::Storage) => {
            return Err(app
                .deny(None, ApiError::internal_code("join_code_persist_failed"))
                .await)
        }
    };
    let member = Member {
        principal: PrincipalId::mint(),
        role,
        joined_at_ms: (app.now)(),
        label: None,
    };
    {
        let mut current = app.workspace();
        if let Err(error) = current.join_member(member.clone(), &app.data) {
            return Err(match error {
                MemberError::Persist(source) => {
                    eprintln!("summrise-console: the join was not persisted: {source}");
                    app.deny(None, ApiError::internal_code("workspace_persist_failed"))
                        .await
                }
                _ => {
                    app.deny(None, ApiError::bad_request("join_code_denied"))
                        .await
                }
            });
        }
        *lock(&app.workspace) = current;
    }
    let (session, token) =
        new_session(&app, "join-code", &workspace.id, role, member.principal).await;
    let mut response = Json(AuthResponse {
        token: hex::encode(&token),
        expires_at_ms: session.expires_at_ms,
    })
    .into_response();
    response.headers_mut().insert(
        header::SET_COOKIE,
        session_cookie(&token, secure_cookie(&app, &headers)),
    );
    Ok(response)
}

/// `GET /members`: any authenticated member of this workspace reads the members list.
pub(super) async fn list_members(
    State(app): State<AppState>,
    _: OperatorSession,
) -> Result<Json<MembersView>, ApiError> {
    if !app.p3_principals {
        return Err(p3_disabled(&app).await);
    }
    Ok(Json(members_view(&app.workspace())))
}

fn member_target(id: &str) -> Result<PrincipalId, ApiError> {
    PrincipalId::from_hex(id).ok_or_else(|| ApiError::bad_request("invalid_principal_id"))
}

/// Map a member-write refusal to its bare wire code. No id from another workspace is disclosed.
async fn member_refusal(app: &AppState, error: MemberError) -> ApiError {
    match error {
        MemberError::NotAdmin => {
            app.deny(None, ApiError::forbidden("workspace_policy_denied"))
                .await
        }
        MemberError::NoSuchMember => app.deny(None, ApiError::not_found("no_such_member")).await,
        MemberError::OwnerImmutable => app.deny(None, ApiError::forbidden("owner_immutable")).await,
        MemberError::AlreadyJoined => {
            app.deny(None, ApiError::bad_request("already_joined"))
                .await
        }
        MemberError::Persist(source) => {
            eprintln!("summrise-console: the member change was not persisted: {source}");
            app.deny(None, ApiError::internal_code("workspace_persist_failed"))
                .await
        }
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct SetMemberRole {
    role: String,
}

/// `POST /members/:id/role`: admin-only. One audited row (the epoch bump), no principal id.
pub(super) async fn set_member_role(
    State(app): State<AppState>,
    session: OperatorSession,
    Path(id): Path<String>,
    Json(request): Json<SetMemberRole>,
) -> Result<Json<MembersView>, ApiError> {
    if !app.p3_principals {
        return Err(p3_disabled(&app).await);
    }
    let target = member_target(&id)?;
    let role = match request.role.as_str() {
        "member" => Role::Member,
        "operator" => Role::Operator,
        "admin" => Role::Admin,
        _ => return Err(app.deny(None, ApiError::bad_request("invalid_role")).await),
    };
    let principal = admin_principal(&app, &session).await?;
    let _write = app.workspace_write.lock().await;
    let mut workspace = app.workspace();
    let workspace_id = workspace.id.to_string();
    match workspace
        .set_member_role(
            &principal,
            &target,
            role,
            &app.data,
            (app.now)(),
            &app.audit,
        )
        .await
    {
        Ok(epoch) => {
            *lock(&app.workspace) = workspace.clone();
            broadcast_epoch(&app, &workspace_id, epoch);
            drop_sessions_for(&app, &target);
            Ok(Json(members_view(&workspace)))
        }
        Err(error) => Err(member_refusal(&app, error).await),
    }
}

/// `POST /members/:id/remove`: admin-only, bumps the epoch and drops that member's sessions.
pub(super) async fn remove_member(
    State(app): State<AppState>,
    session: OperatorSession,
    Path(id): Path<String>,
) -> Result<StatusCode, ApiError> {
    if !app.p3_principals {
        return Err(p3_disabled(&app).await);
    }
    let target = member_target(&id)?;
    let principal = admin_principal(&app, &session).await?;
    let _write = app.workspace_write.lock().await;
    let mut workspace = app.workspace();
    let workspace_id = workspace.id.to_string();
    match workspace
        .remove_member(&principal, &target, &app.data, (app.now)(), &app.audit)
        .await
    {
        Ok(epoch) => {
            *lock(&app.workspace) = workspace;
            broadcast_epoch(&app, &workspace_id, epoch);
            drop_sessions_for(&app, &target);
            Ok(StatusCode::NO_CONTENT)
        }
        Err(error) => Err(member_refusal(&app, error).await),
    }
}

/// The one revocation mechanism: a member's old sessions stop being credentials. No audit row here -
/// the epoch row written by the member change is the only row.
fn drop_sessions_for(app: &AppState, target: &PrincipalId) {
    let mut sessions = lock(&app.sessions);
    sessions.retain(|session| session.principal != *target);
    if let Err(error) = crate::auth::save_sessions(&app.data, &sessions) {
        eprintln!("summrise-console: the dropped sessions could not be persisted: {error}");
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
