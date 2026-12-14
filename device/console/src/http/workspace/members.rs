//! The P3 principals: the members list, the join codes, `/join`, and the member writes.
//!
//! Split from `http/workspace.rs` (its third cut): the member and join handlers, their request
//! and answer shapes, and the helpers only they use. `http/workspace.rs` re-exports the handlers,
//! so the router keeps reading `workspace::<handler>`; the admin guard comes from
//! `workspace::admin_principal`, re-exported by the parent from `workspace/core.rs`.

use axum::extract::{Path, State};
use axum::http::{header, HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::Json;
use serde::{Deserialize, Serialize};

use crate::hex;
use crate::joins::{IssueError as JoinIssueError, RedeemError as JoinRedeemError};
use crate::workspace::{Member, MemberError, PrincipalId, Role, Workspace};

use super::super::{
    broadcast_epoch, lock, new_session, secure_cookie, session_cookie, sign_in_origin_refused,
    ApiError, AppState, AuthResponse, OperatorSession,
};
use super::admin_principal;

/// The members list the page reads. Every field is server-derived: no request chooses a role.
#[derive(Serialize)]
pub(crate) struct MemberView {
    principal: String,
    role: &'static str,
    joined_at_ms: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    label: Option<String>,
}

#[derive(Serialize)]
pub(crate) struct MembersView {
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
pub(crate) struct IssueJoinCode {
    role: String,
}

pub(crate) async fn issue_member_join_code(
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
pub(crate) struct JoinWorkspace {
    code: String,
}

pub(crate) async fn join_workspace(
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
pub(crate) async fn list_members(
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
pub(crate) struct SetMemberRole {
    role: String,
}

/// `POST /members/:id/role`: admin-only. One audited row (the epoch bump), no principal id.
pub(crate) async fn set_member_role(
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
pub(crate) async fn remove_member(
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
