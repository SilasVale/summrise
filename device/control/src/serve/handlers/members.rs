//! The workspace principals (`/members`, `/members/join-codes`, `/members/:id/role`,
//! `/members/:id/remove`).
//!
//! Ported from the console's `http/workspace/members.rs`. The member list is always on (M3b
//! removes the P3 staging flag: a fresh hosted workspace is the one principal, and join codes
//! are the only way a second principal joins). `POST /join` is not moved: the member join flow
//! is C5c's and a hub entry mounts no unauthenticated join route here.

use axum::extract::{Path, State};
use axum::http::StatusCode;
use axum::Json;
use serde::Serialize;

use crate::joins::IssueError as JoinIssueError;
use crate::workspace::{MemberError, PrincipalId, Role, Workspace};

use super::super::error::ApiError;
use super::super::state::{ControlCaller, ControlState};
use super::super::wire::{IssueJoinCode, SetMemberRole};
use super::{deny, record};

/// The members list the page reads. Every field is server-derived: no request chooses a role.
#[derive(Serialize)]
pub struct MemberView {
    principal: String,
    role: &'static str,
    joined_at_ms: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    label: Option<String>,
}

/// The members list and the principal count the workspace default is computed from.
#[derive(Serialize)]
pub struct MembersView {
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

/// `GET /members`: any authenticated member of this workspace reads the members list.
pub async fn list_members(
    State(state): State<ControlState>,
    _caller: ControlCaller,
) -> Json<MembersView> {
    Json(members_view(&state.workspace()))
}

/// `POST /members/join-codes`: an admin mints a one-time code for a member or operator to join.
/// `admin` is refused: it stays the operator token's gift.
pub async fn issue_member_join_code(
    State(state): State<ControlState>,
    caller: ControlCaller,
    Json(request): Json<IssueJoinCode>,
) -> Result<Json<serde_json::Value>, ApiError> {
    caller.require_admin(&state).await?;
    let principal = caller.principal();
    let role = match request.role.as_str() {
        "member" => Role::Member,
        "operator" => Role::Operator,
        _ => {
            return Err(deny(&state, None, ApiError::bad_request("invalid_role")).await);
        }
    };
    let now = state.now_ms();
    let issued = {
        let mut codes = state
            .role()
            .joins
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        codes.issue(now, &principal.workspace, role)
    };
    let (code, expires_at_ms) = match issued {
        Ok(issued) => issued,
        Err(JoinIssueError::TooMany) => {
            return Err(deny(&state, None, ApiError::too_many("join_code_limit_reached")).await);
        }
        Err(JoinIssueError::Storage) => {
            return Err(deny(
                &state,
                None,
                ApiError::internal_code("join_code_persist_failed"),
            )
            .await);
        }
    };
    record(
        &state,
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

fn member_target(id: &str) -> Result<PrincipalId, ApiError> {
    PrincipalId::from_hex(id).ok_or_else(|| ApiError::bad_request("invalid_principal_id"))
}

/// Map a member-write refusal to its bare wire code and one audited `denied` row. No id from
/// another workspace is disclosed.
async fn member_refusal(state: &ControlState, error: MemberError) -> ApiError {
    match error {
        MemberError::NotAdmin => {
            deny(state, None, ApiError::forbidden("workspace_policy_denied")).await
        }
        MemberError::NoSuchMember => deny(state, None, ApiError::not_found("no_such_member")).await,
        MemberError::OwnerImmutable => {
            deny(state, None, ApiError::forbidden("owner_immutable")).await
        }
        MemberError::AlreadyJoined => {
            deny(state, None, ApiError::bad_request("already_joined")).await
        }
        MemberError::Persist(source) => {
            eprintln!("summrise-control: the member change was not persisted: {source}");
            deny(
                state,
                None,
                ApiError::internal_code("workspace_persist_failed"),
            )
            .await
        }
    }
}

/// After one member write bumped the workspace epoch: reload the subkey when the next
/// certificate is installed, then publish the signed epoch fact through the sink. A reload
/// that fails leaves the old leaf (the next mint refuses closed); the bump itself stays
/// persisted and is not rolled back.
fn publish_epoch_after_bump(state: &ControlState, epoch: u64, now_ms: u64) {
    let role = state.role();
    let _ = role.reload_subkey(now_ms);
    role.publish_epoch_fact(epoch, now_ms);
}

/// `POST /members/:id/role`: admin-only. One audited epoch row, no principal id.
pub async fn set_member_role(
    State(state): State<ControlState>,
    caller: ControlCaller,
    Path(id): Path<String>,
    Json(request): Json<SetMemberRole>,
) -> Result<Json<MembersView>, ApiError> {
    let target = member_target(&id)?;
    let role = match request.role.as_str() {
        "member" => Role::Member,
        "operator" => Role::Operator,
        "admin" => Role::Admin,
        _ => {
            return Err(deny(&state, None, ApiError::bad_request("invalid_role")).await);
        }
    };
    caller.require_admin(&state).await?;
    let principal = caller.principal();
    let _write = state.role().workspace_write.lock().await;
    let mut workspace = state.workspace();
    let control_dir = state.role().control_dir.clone();
    let now = state.now_ms();
    match workspace
        .set_member_role(&principal, &target, role, &control_dir, now, state.audit())
        .await
    {
        Ok(epoch) => {
            *state
                .role()
                .workspace
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner()) = workspace.clone();
            publish_epoch_after_bump(&state, epoch, now);
            Ok(Json(members_view(&workspace)))
        }
        Err(error) => Err(member_refusal(&state, error).await),
    }
}

/// `POST /members/:id/remove`: admin-only, bumps the epoch (which invalidates that member's
/// old assertions/tokens). The console's session-drop leg is gone: the hub keeps no console
/// sessions, and the epoch bump is the one revocation mechanism.
pub async fn remove_member(
    State(state): State<ControlState>,
    caller: ControlCaller,
    Path(id): Path<String>,
) -> Result<StatusCode, ApiError> {
    let target = member_target(&id)?;
    caller.require_admin(&state).await?;
    let principal = caller.principal();
    let _write = state.role().workspace_write.lock().await;
    let mut workspace = state.workspace();
    let control_dir = state.role().control_dir.clone();
    let now = state.now_ms();
    match workspace
        .remove_member(&principal, &target, &control_dir, now, state.audit())
        .await
    {
        Ok(epoch) => {
            *state
                .role()
                .workspace
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner()) = workspace;
            publish_epoch_after_bump(&state, epoch, now);
            Ok(StatusCode::NO_CONTENT)
        }
        Err(error) => Err(member_refusal(&state, error).await),
    }
}
