//! The one surviving `/next` route (`GET /next`): redeeming a `--login-link` code.
//!
//! Split from `http.rs` as one contiguous section: the query shape and the handler that spends the
//! one-time code, opens the same session a sign-in would and sets the page's cookie. The router in
//! `http.rs` still owns the path registration; this module owns the handler body. Its reach into
//! the parent is the shared seams every operator route uses: `AppState`, the session helpers and
//! the cookie/CSRF helpers of `http/forwarded.rs`.

use super::*;

#[derive(Deserialize)]
pub(super) struct LoginLinkQuery {
    /// The one-time code `--login-link` put in the URL; spent, never displayed.
    code: Option<String>,
}

/// `GET /next`: the one route of the deleted maud surface that still has a caller.
///
/// `--login-link` prints `<public-url>?code=…`, and `GET /` forwards that `code` query here
/// because the React page does not redeem it. The redemption is the whole route now: it spends
/// the code, sets the same cookie the React page reads, and lands on `/`. A request without a
/// code (a stale bookmark) simply goes home. There is no page here, and nothing else under
/// `/next` exists.
pub(super) async fn login_link(
    State(app): State<AppState>,
    headers: HeaderMap,
    Query(query): Query<LoginLinkQuery>,
) -> Response {
    let Some(code) = query.code.as_deref() else {
        return Redirect::to("/").into_response();
    };
    // CSRF-1 phase 2 (login CSRF): the legitimate entry is an emailed link's
    // top-level navigation. A cross-site/site fetch marker refuses here,
    // BEFORE the one-time code is spent, so the refusal cannot burn it.
    if login_link_cross_site(&headers) {
        return app
            .refuse_as(
                None,
                ApiError::forbidden("csrf_origin_refused"),
                "sign_in_cross_origin",
            )
            .await
            .into_response();
    }
    if let Err(reason) = crate::store::spend_login_code(&app.data, code, (app.now)()) {
        eprintln!("summrise-console: refused a login code: {reason}");
        return (
            StatusCode::UNAUTHORIZED,
            "That sign-in link was not accepted.",
        )
            .into_response();
    }
    let Ok(workspace) = local_workspace(&app) else {
        return (
            StatusCode::INTERNAL_SERVER_ERROR,
            "The sign-in could not be completed.",
        )
            .into_response();
    };
    let (_session, token) = new_session(
        &app,
        "login-link",
        &workspace.id,
        Role::Admin,
        PrincipalId::OWNER,
    )
    .await;
    let mut response = Redirect::to("/").into_response();
    response.headers_mut().insert(
        header::SET_COOKIE,
        session_cookie(&token, secure_cookie(&app, &headers)),
    );
    response
}
