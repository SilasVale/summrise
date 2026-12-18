//! Hostless group page handlers and hostless branches for the existing `/api/group/*` routes.
//!
//! Slice 4's page contract (`slice4/page-contract-plan.md` §2) is the shape: reads are local
//! canonical state, actions are local signed operations/fence proposals with named refusals.
//! Existing paths keep their names; when this machine has hostless state (or no legacy host is
//! configured, or the request is hostless-shaped) the hostless branch answers, otherwise the
//! unchanged legacy host handler runs. `/api/group/mcp` and `/api/group/audit` are slice 3's and
//! are not routed here.

use std::sync::Arc;

use axum::body::Bytes;
use axum::extract::{Path, State};
use axum::http::{header, HeaderValue, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::Json;
use serde_json::{json, Value};

use super::app_state::AppState;
use crate::group::fence::HostlessStore;
use crate::group::hostless::{self, HostlessError, HostlessNode};

fn json_status(status: StatusCode, body: Value) -> Response {
    (status, Json(body)).into_response()
}

fn error_response(error: HostlessError) -> Response {
    let status = hostless_status(&error.code);
    let mut body = json!({
        "error": { "code": error.code, "message": error.message },
        "message": error.message,
    });
    if let Some(retry_after_ms) = error.retry_after_ms {
        body["retry_after_ms"] = json!(retry_after_ms);
    }
    let mut response = json_status(status, body);
    if let Some(retry_after_ms) = error.retry_after_ms {
        if matches!(
            status,
            StatusCode::TOO_MANY_REQUESTS
                | StatusCode::SERVICE_UNAVAILABLE
                | StatusCode::GATEWAY_TIMEOUT
        ) {
            let seconds = retry_after_ms.div_ceil(1000).max(1);
            if let Ok(value) = HeaderValue::from_str(&seconds.to_string()) {
                response.headers_mut().insert(header::RETRY_AFTER, value);
            }
        }
    }
    response
}

fn respond(result: Result<Value, HostlessError>) -> Response {
    match result {
        Ok(value) => json_status(StatusCode::OK, value),
        Err(error) => error_response(error),
    }
}

fn bad_request(code: &str, message: &str) -> Response {
    error_response(HostlessError::new(code, message))
}

/// The page's closed HTTP mapping for hostless codes (slice4 §2.5).
fn hostless_status(code: &str) -> StatusCode {
    match code {
        // Malformed / retired input.
        "invalid_request"
        | "invalid_name"
        | "invalid_code"
        | "invalid_anchor"
        | "invalid_invite"
        | "invalid_blob"
        | "invalid_recovery_blob"
        | "device_in_wrapper"
        | "unsupported_authority"
        | "invalid_limit"
        | "host_address_retired"
        | "explicit_scope_required"
        | "invalid_operation"
        | "invalid_token"
        | "invalid_witness"
        | "policy_unchanged"
        | "invalid_request_sig" => StatusCode::BAD_REQUEST,
        // Token/epoch admission.
        "stale_epoch" | "unknown_token" | "unsupported_credential" => StatusCode::UNAUTHORIZED,
        // Role/authority.
        "admin_required"
        | "not_a_member"
        | "not_member"
        | "not_eligible"
        | "not_in_recovery"
        | "not_target"
        | "legacy_grant_refused"
        | "forbidden"
        | "admin_removal_requires_fence"
        | "admin_leave_requires_fence" => StatusCode::FORBIDDEN,
        // Missing / unknown / removed (anti-oracle: unknown and removed collapse).
        "unknown_device" | "no_such_token" | "no_such_invite" | "no_such_proposal"
        | "no_such_fence" | "invite_not_found" | "no_such_machine" => StatusCode::NOT_FOUND,
        // Sized input.
        "payload_too_large" => StatusCode::PAYLOAD_TOO_LARGE,
        // Rate limit.
        "rate_limited" => StatusCode::TOO_MANY_REQUESTS,
        // Storage/internal (closed errors, never a silent reset).
        "storage_error" | "internal_error" => StatusCode::INTERNAL_SERVER_ERROR,
        // Not joined is a state conflict the page renders as the local-only state, matching the
        // legacy page group handlers' `NoConfig` answer (409 `not_joined`). The `/mcp/all`
        // gateway keeps its own 503 `not_joined` refusal before token auth.
        "not_joined" => StatusCode::CONFLICT,
        // Peer/availability.
        "target_unreachable"
        | "no_peer_route"
        | "join_unreachable"
        | "invite_not_synced"
        | "group_service_unavailable"
        | "unreachable"
        | "no_mesh"
        | "hostless_unavailable"
        | "mcp_not_available"
        | "not_synced" => StatusCode::SERVICE_UNAVAILABLE,
        "timeout" => StatusCode::GATEWAY_TIMEOUT,
        // State conflicts (the default: a named state the page renders).
        _ => StatusCode::CONFLICT,
    }
}

enum Mode {
    /// Hostless state exists (or the request is hostless-shaped): handle here.
    Hostless(Arc<HostlessNode>),
    /// No hostless state and a legacy host path is configured: delegate to the legacy handler.
    Legacy,
    /// Hostless state exists on disk but the node could not be opened: closed error.
    Broken(Response),
}

fn legacy_host_present(app: &AppState) -> bool {
    crate::mesh::installed_group_host().is_some()
        || app.data.join("group-client.json").is_file()
        || app.data.join("group.json").is_file()
        || app.data.join("control/group.json").is_file()
}

fn mode(app: &AppState, hostless_shaped: bool) -> Mode {
    match hostless::installed() {
        Some(node) => {
            let has_state = HostlessStore::new(node.data_dir()).ledger_path().is_file();
            if has_state || hostless_shaped || !legacy_host_present(app) {
                Mode::Hostless(node)
            } else {
                Mode::Legacy
            }
        }
        None => {
            if HostlessStore::new(&app.data).ledger_path().is_file() {
                Mode::Broken(error_response(HostlessError::new(
                    "storage_error",
                    "hostless group state exists but the hostless service could not be opened; repair or restore the store",
                )))
            } else if hostless_shaped {
                Mode::Broken(error_response(HostlessError::new(
                    "group_service_unavailable",
                    "the hostless group service is not running in this process",
                )))
            } else {
                Mode::Legacy
            }
        }
    }
}

// Axum handlers return `Response` on the error path; boxing it would add a deref at every call site.
#[allow(clippy::result_large_err)]
fn parse_body(body: &Bytes) -> Result<Value, Response> {
    if body.is_empty() {
        return Ok(json!({}));
    }
    serde_json::from_slice::<Value>(body)
        .map_err(|_| bad_request("invalid_request", "the request body is not valid JSON"))
}

fn parse_str_field<'a>(body: &'a Value, field: &str) -> Option<&'a str> {
    body.get(field)
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|value| !value.is_empty())
}

fn hostless_shaped_join(body: &Value) -> bool {
    body.get("invite").is_some()
        || body.get("invite_uri").is_some()
        || body.get("invite_token").is_some()
        || body.get("invite_link").is_some()
}

fn hostless_shaped_create(body: &Value) -> bool {
    body.get("anchor_pubkey").is_some()
        || body.get("hostless").and_then(Value::as_bool) == Some(true)
}

// ── Existing routes with a hostless branch ─────────────────────────────────────────────────

pub(super) async fn status(State(app): State<AppState>) -> Response {
    match mode(&app, false) {
        Mode::Hostless(node) => respond(node.status().await),
        Mode::Broken(response) => response,
        Mode::Legacy => super::group::group_status(State(app)).await,
    }
}

pub(super) async fn fleet(State(app): State<AppState>) -> Response {
    match mode(&app, false) {
        Mode::Hostless(node) => respond(node.fleet().await),
        Mode::Broken(response) => response,
        Mode::Legacy => super::group::group_fleet(State(app)).await,
    }
}

pub(super) async fn tokens(State(app): State<AppState>) -> Response {
    match mode(&app, false) {
        Mode::Hostless(node) => respond(node.tokens().await),
        Mode::Broken(response) => response,
        Mode::Legacy => super::group::group_tokens(State(app)).await,
    }
}

pub(super) async fn token_create(State(app): State<AppState>, body: Bytes) -> Response {
    match mode(&app, false) {
        Mode::Hostless(node) => match parse_body(&body) {
            Ok(body) => respond(node.mint_token(&body).await),
            Err(response) => response,
        },
        Mode::Broken(response) => response,
        Mode::Legacy => super::group::group_token_create(State(app), body).await,
    }
}

pub(super) async fn token_revoke(State(app): State<AppState>, Path(id): Path<String>) -> Response {
    match mode(&app, false) {
        Mode::Hostless(node) => respond(node.revoke_token(id.trim()).await),
        Mode::Broken(response) => response,
        Mode::Legacy => super::group::group_token_revoke(State(app), Path(id)).await,
    }
}

pub(super) async fn epoch(State(app): State<AppState>) -> Response {
    match mode(&app, false) {
        Mode::Hostless(node) => respond(node.epoch().await),
        Mode::Broken(response) => response,
        Mode::Legacy => super::group::group_epoch(State(app)).await,
    }
}

pub(super) async fn create(State(app): State<AppState>, body: Bytes) -> Response {
    let value = match parse_body(&body) {
        Ok(value) => value,
        Err(response) => return response,
    };
    match mode(&app, hostless_shaped_create(&value)) {
        Mode::Hostless(node) => {
            let Some(name) = parse_str_field(&value, "name") else {
                return bad_request("invalid_name", "the group needs a name");
            };
            let Some(anchor) = parse_str_field(&value, "anchor_pubkey") else {
                return bad_request(
                    "invalid_anchor",
                    "creating a group requires the offline recovery anchor public key (64-hex Ed25519)",
                );
            };
            let hints = value.get("hints").cloned();
            respond(node.create(name, anchor, hints).await)
        }
        Mode::Broken(response) => response,
        Mode::Legacy => super::group::group_create(State(app), body).await,
    }
}

pub(super) async fn join(State(app): State<AppState>, body: Bytes) -> Response {
    let value = match parse_body(&body) {
        Ok(value) => value,
        Err(response) => return response,
    };
    match mode(&app, hostless_shaped_join(&value)) {
        Mode::Hostless(node) => respond(node.join(&value).await),
        Mode::Broken(response) => response,
        Mode::Legacy => super::group::group_join(State(app), body).await,
    }
}

pub(super) async fn enroll(State(app): State<AppState>, body: Bytes) -> Response {
    let value = match parse_body(&body) {
        Ok(value) => value,
        Err(response) => return response,
    };
    match mode(&app, false) {
        Mode::Hostless(node) => respond(node.invite(&value).await),
        Mode::Broken(response) => response,
        Mode::Legacy => {
            let _ = body;
            super::group::group_enroll(State(app)).await
        }
    }
}

pub(super) async fn pair(State(app): State<AppState>, body: Bytes) -> Response {
    let value = match parse_body(&body) {
        Ok(value) => value,
        Err(response) => return response,
    };
    match mode(&app, false) {
        Mode::Hostless(node) => respond(node.promote(&value, true).await),
        Mode::Broken(response) => response,
        Mode::Legacy => {
            let _ = body;
            super::group::group_pair(State(app)).await
        }
    }
}

pub(super) async fn pair_redeem(State(app): State<AppState>, body: Bytes) -> Response {
    let value = match parse_body(&body) {
        Ok(value) => value,
        Err(response) => return response,
    };
    match mode(&app, false) {
        Mode::Hostless(node) => match parse_str_field(&value, "code") {
            Some(code) => respond(node.pair_redeem(code).await),
            None => bad_request("invalid_code", "the redeem body needs a pairing `code`"),
        },
        Mode::Broken(response) => response,
        Mode::Legacy => super::group::group_pair_redeem(State(app), body).await,
    }
}

pub(super) async fn rename(State(app): State<AppState>, body: Bytes) -> Response {
    let value = match parse_body(&body) {
        Ok(value) => value,
        Err(response) => return response,
    };
    match mode(&app, false) {
        Mode::Hostless(node) => match parse_str_field(&value, "name") {
            Some(name) => respond(node.rename(name).await),
            None => bad_request("invalid_name", "the rename body needs a `name`"),
        },
        Mode::Broken(response) => response,
        Mode::Legacy => super::group::group_rename(State(app), body).await,
    }
}

pub(super) async fn leave(State(app): State<AppState>, body: Bytes) -> Response {
    match mode(&app, false) {
        Mode::Hostless(node) => {
            let _ = body;
            respond(node.leave().await)
        }
        Mode::Broken(response) => response,
        Mode::Legacy => {
            let _ = body;
            super::group::group_leave(State(app)).await
        }
    }
}

pub(super) async fn machine_remove(
    State(app): State<AppState>,
    Path(id): Path<String>,
) -> Response {
    match mode(&app, false) {
        Mode::Hostless(node) => respond(node.remove_machine(id.trim(), &json!({})).await),
        Mode::Broken(response) => response,
        Mode::Legacy => super::group::group_machine_remove(State(app), Path(id)).await,
    }
}

// ── Hostless-only routes ───────────────────────────────────────────────────────────────────

// Same as `parse_body`: the handler error is the response itself.
#[allow(clippy::result_large_err)]
fn hostless_node(app: &AppState) -> Result<Arc<HostlessNode>, Response> {
    match mode(app, false) {
        Mode::Hostless(node) => Ok(node),
        Mode::Broken(response) => Err(response),
        Mode::Legacy => Err(error_response(HostlessError::new(
            "not_joined",
            "this machine has no hostless group state",
        ))),
    }
}

pub(super) async fn invite(State(app): State<AppState>, body: Bytes) -> Response {
    let node = match hostless_node(&app) {
        Ok(node) => node,
        Err(response) => return response,
    };
    match parse_body(&body) {
        Ok(value) => respond(node.invite(&value).await),
        Err(response) => response,
    }
}

pub(super) async fn invites(State(app): State<AppState>) -> Response {
    let node = match hostless_node(&app) {
        Ok(node) => node,
        Err(response) => return response,
    };
    respond(node.invites().await)
}

pub(super) async fn revoke_invite(State(app): State<AppState>, Path(id): Path<String>) -> Response {
    let node = match hostless_node(&app) {
        Ok(node) => node,
        Err(response) => return response,
    };
    respond(node.revoke_invite(id.trim()).await)
}

pub(super) async fn promote(State(app): State<AppState>, body: Bytes) -> Response {
    let node = match hostless_node(&app) {
        Ok(node) => node,
        Err(response) => return response,
    };
    match parse_body(&body) {
        Ok(value) => respond(node.promote(&value, false).await),
        Err(response) => response,
    }
}

pub(super) async fn accept(State(app): State<AppState>, body: Bytes) -> Response {
    let node = match hostless_node(&app) {
        Ok(node) => node,
        Err(response) => return response,
    };
    let value = match parse_body(&body) {
        Ok(value) => value,
        Err(response) => return response,
    };
    let fence_id =
        parse_str_field(&value, "proposal_id").or_else(|| parse_str_field(&value, "fence_id"));
    match fence_id {
        Some(fence_id) => respond(node.accept_proposal(fence_id).await),
        None => bad_request(
            "invalid_request",
            "the accept body needs a `proposal_id` (or redeem a pairing code at /pair/redeem)",
        ),
    }
}

pub(super) async fn proposals(State(app): State<AppState>) -> Response {
    let node = match hostless_node(&app) {
        Ok(node) => node,
        Err(response) => return response,
    };
    respond(node.proposals().await)
}

pub(super) async fn sign_proposal(State(app): State<AppState>, Path(id): Path<String>) -> Response {
    let node = match hostless_node(&app) {
        Ok(node) => node,
        Err(response) => return response,
    };
    respond(node.sign_proposal(id.trim()).await)
}

pub(super) async fn withdraw_proposal(
    State(app): State<AppState>,
    Path(id): Path<String>,
) -> Response {
    let node = match hostless_node(&app) {
        Ok(node) => node,
        Err(response) => return response,
    };
    respond(node.withdraw_proposal(id.trim()).await)
}

pub(super) async fn decline_proposal(
    State(app): State<AppState>,
    Path(id): Path<String>,
) -> Response {
    let node = match hostless_node(&app) {
        Ok(node) => node,
        Err(response) => return response,
    };
    respond(node.decline_proposal(id.trim()).await)
}

pub(super) async fn export_proposal(State(app): State<AppState>, body: Bytes) -> Response {
    let node = match hostless_node(&app) {
        Ok(node) => node,
        Err(response) => return response,
    };
    let value = match parse_body(&body) {
        Ok(value) => value,
        Err(response) => return response,
    };
    match parse_str_field(&value, "proposal_id") {
        Some(id) => respond(node.export_proposal(id).await),
        None => bad_request("invalid_request", "the export body needs a `proposal_id`"),
    }
}

pub(super) async fn import_proposal(State(app): State<AppState>, body: Bytes) -> Response {
    let node = match hostless_node(&app) {
        Ok(node) => node,
        Err(response) => return response,
    };
    match parse_body(&body) {
        Ok(value) => respond(node.import_proposal(&value).await),
        Err(response) => response,
    }
}

pub(super) async fn recovery(State(app): State<AppState>) -> Response {
    let node = match hostless_node(&app) {
        Ok(node) => node,
        Err(response) => return response,
    };
    respond(node.recovery_status().await)
}

pub(super) async fn recovery_export(State(app): State<AppState>) -> Response {
    let node = match hostless_node(&app) {
        Ok(node) => node,
        Err(response) => return response,
    };
    respond(node.recovery_export().await)
}

pub(super) async fn recovery_import(State(app): State<AppState>, body: Bytes) -> Response {
    let node = match hostless_node(&app) {
        Ok(node) => node,
        Err(response) => return response,
    };
    match parse_body(&body) {
        Ok(value) => respond(node.recovery_import(&value).await),
        Err(response) => response,
    }
}

pub(super) async fn recovery_accept(State(app): State<AppState>, body: Bytes) -> Response {
    let node = match hostless_node(&app) {
        Ok(node) => node,
        Err(response) => return response,
    };
    let value = match parse_body(&body) {
        Ok(value) => value,
        Err(response) => return response,
    };
    match parse_str_field(&value, "fence_id").or_else(|| parse_str_field(&value, "proposal_id")) {
        Some(fence_id) => respond(node.recovery_accept(fence_id).await),
        None => bad_request(
            "invalid_request",
            "the recovery accept body needs a `fence_id`",
        ),
    }
}

pub(super) async fn sync(State(app): State<AppState>, body: Bytes) -> Response {
    let node = match hostless_node(&app) {
        Ok(node) => node,
        Err(response) => return response,
    };
    let value = match parse_body(&body) {
        Ok(value) => value,
        Err(response) => return response,
    };
    respond(node.sync_now(&value).await)
}

pub(super) async fn epoch_bump(State(app): State<AppState>) -> Response {
    let node = match hostless_node(&app) {
        Ok(node) => node,
        Err(response) => return response,
    };
    respond(node.epoch_bump().await)
}

pub(super) async fn compact(State(app): State<AppState>) -> Response {
    let node = match hostless_node(&app) {
        Ok(node) => node,
        Err(response) => return response,
    };
    respond(node.compact().await)
}

pub(super) async fn policy(State(app): State<AppState>, body: Bytes) -> Response {
    let node = match hostless_node(&app) {
        Ok(node) => node,
        Err(response) => return response,
    };
    match parse_body(&body) {
        Ok(value) => respond(node.policy(&value).await),
        Err(response) => response,
    }
}
