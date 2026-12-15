//! The one surviving workspace-named console route: `POST /join`.
//!
//! The workspace profile, grants, mesh record, service ACL, shares, member writes, peer door and
//! assertion mint moved to `summrise-control` (C5b M3b, C3). The join-code redemption stays here
//! with the console's own session mint until C5c-5 retires `/join` with the console sessions
//! (C5b M3b design §3.2 row 37, Lead O4): it needs no prior session, spends one join code and
//! mints a console session at the role the code carried. It reads the moved domain types through
//! the console's re-export shims (`crate::joins`, `crate::workspace`), not a control handler.

use axum::extract::State;
use axum::http::{header, HeaderMap};
use axum::response::{IntoResponse, Response};
use axum::Json;
use serde::Deserialize;

use crate::hex;
use crate::joins::RedeemError as JoinRedeemError;
use crate::workspace::{Member, MemberError, PrincipalId};

use super::{
    lock, new_session, secure_cookie, session_cookie, sign_in_origin_refused, ApiError, AppState,
    AuthResponse,
};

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

#[cfg(test)]
mod tests {
    use super::super::ops_http_tests::real_console;
    use super::*;
    use crate::workspace::Role;
    use axum::body::Body;
    use axum::http::{Request, StatusCode};
    use serde_json::{json, Value};
    use tower::ServiceExt;

    /// Seed one join code in the console's own store and return it.
    fn issue_code(
        console: &crate::http::Console,
        workspace: &crate::workspace::WorkspaceId,
        role: Role,
    ) -> String {
        let mut codes = lock(&console.inner.joins);
        let (code, _expires) = codes
            .issue(1_000, workspace, role)
            .expect("a join code is issued");
        code
    }

    async fn join(
        console: &crate::http::Console,
        body: Value,
        origin: Option<&str>,
    ) -> (StatusCode, Option<String>, Value) {
        let mut request = Request::builder()
            .method("POST")
            .uri("/join")
            .header(header::CONTENT_TYPE, "application/json");
        if let Some(origin) = origin {
            request = request.header(header::ORIGIN, origin);
        }
        let request = request
            .body(Body::from(body.to_string()))
            .expect("a request");
        let response = console
            .router()
            .oneshot(request)
            .await
            .expect("the router answers");
        let status = response.status();
        let cookie = response
            .headers()
            .get(header::SET_COOKIE)
            .and_then(|value| value.to_str().ok())
            .map(str::to_owned);
        let bytes = axum::body::to_bytes(response.into_body(), 1 << 20)
            .await
            .expect("a bounded body");
        let body = serde_json::from_slice(&bytes).unwrap_or(Value::Null);
        (status, cookie, body)
    }

    /// A join code is one credential for one session: it mints the role it carried (never the
    /// owner), sets the session cookie, and a second use is refused as spent.
    #[tokio::test]
    async fn a_join_code_mints_a_session_at_its_role_and_is_spent_once() {
        let console = real_console();
        let workspace = console.inner.workspace_id();
        let code = issue_code(&console, &workspace, Role::Operator);

        let (status, cookie, body) = join(&console, json!({ "code": code }), None).await;
        assert_eq!(status, StatusCode::OK, "the join: {body}");
        assert_eq!(
            body["token"].as_str().map(str::len),
            Some(64),
            "a session token: {body}"
        );
        assert!(body["expires_at_ms"].is_u64(), "an expiry: {body}");
        assert!(
            cookie.unwrap_or_default().starts_with("summrise_session="),
            "the join sets the console session cookie"
        );

        let workspace = console.inner.workspace();
        assert_eq!(
            workspace.principal_count(),
            2,
            "the owner and the joined operator"
        );
        let joined = workspace
            .effective_members()
            .into_iter()
            .find(|member| member.role == Role::Operator)
            .expect("the joined principal is an operator");
        assert_ne!(
            joined.principal,
            PrincipalId::OWNER,
            "a join never mints the owner"
        );

        let (status, cookie, body) = join(&console, json!({ "code": code }), None).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "one-time: {body}");
        assert_eq!(body["error"], json!("join_code_denied"));
        assert!(cookie.is_none(), "a refused join sets no cookie");
    }

    /// A foreign workspace's code is refused with a bare code and stays unspent for its issuer.
    #[tokio::test]
    async fn a_join_code_from_another_workspace_is_refused_and_stays_unspent() {
        let console = real_console();
        let local = console.inner.workspace_id();
        let foreign = crate::workspace::Workspace::fixture(0x22).id;
        let code = issue_code(&console, &foreign, Role::Member);

        let (status, _cookie, body) = join(&console, json!({ "code": code }), None).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "a foreign code: {body}");
        assert_eq!(body["error"], json!("join_code_denied"));
        assert_eq!(
            console.inner.workspace().principal_count(),
            1,
            "a foreign code adds no principal"
        );

        // The refusal never spent it: its real workspace can still join with the same code.
        let _ = local;
        let code_for_local = issue_code(&console, &local, Role::Member);
        let (status, _cookie, body) = join(&console, json!({ "code": code_for_local }), None).await;
        assert_eq!(status, StatusCode::OK, "a local code joins: {body}");
    }

    /// The join handler carries its own sign-in source check: a cross-origin POST mints nothing
    /// and spends no code.
    #[tokio::test]
    async fn a_cross_origin_join_is_refused_without_spending_the_code() {
        let console = real_console();
        let workspace = console.inner.workspace_id();
        let code = issue_code(&console, &workspace, Role::Member);

        let (status, cookie, body) = join(
            &console,
            json!({ "code": code }),
            Some("https://evil.example"),
        )
        .await;
        assert_eq!(status, StatusCode::FORBIDDEN, "cross-origin: {body}");
        assert_eq!(body["error"], json!("csrf_origin_refused"));
        assert!(cookie.is_none(), "a refused join sets no cookie");
        assert_eq!(
            console.inner.workspace().principal_count(),
            1,
            "a refused join adds no principal"
        );

        let (status, _cookie, body) = join(&console, json!({ "code": code }), None).await;
        assert_eq!(
            status,
            StatusCode::OK,
            "the code survived the refusal: {body}"
        );
    }

    /// A missing or unknown code mints no session; the wire refusal is a bare code.
    #[tokio::test]
    async fn a_missing_or_unknown_join_code_mints_nothing() {
        let console = real_console();
        for (body, want) in [
            (json!({}), StatusCode::UNPROCESSABLE_ENTITY),
            (json!({ "code": "00".repeat(32) }), StatusCode::BAD_REQUEST),
        ] {
            let (status, cookie, answer) = join(&console, body, None).await;
            assert_eq!(status, want, "{answer}");
            assert!(cookie.is_none(), "no cookie for {answer}");
        }
        assert_eq!(console.inner.workspace().principal_count(), 1);
    }
}
