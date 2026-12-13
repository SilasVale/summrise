//! The panel's enrollment doors: the JSON `/api/enroll` and the rendered form half.
//!
//! [`enroll_from_panel`] answers the page's JSON call and [`enroll_from_panel_form`] the HTML form;
//! both share the same gates and [`crate::enroll::enroll`] call, and each carries only the types
//! and helpers it uses (`PanelEnroll`, `PanelEnrollForm`, `checked`, `enroll_error_code`). The
//! router in [`crate::http`] mounts them beside the update form.

use super::*;

/// The panel's enrollment request, as the page sends it. `force` and `allow_plaintext` are the two
/// operator decisions the form exposes; the URL/code rules are `enroll`'s, not duplicated here.
#[derive(Deserialize)]
struct PanelEnroll {
    console_url: String,
    code: String,
    force: Option<bool>,
    allow_plaintext: Option<bool>,
}
/// `POST /api/enroll`: enrol this machine with the one-time code the console minted for it.
///
/// Three gates, in this order: the peer must be loopback (the listener already binds there; this also
/// refuses a request that arrived through something else), the header must carry this boot's panel
/// token, and only then does `enroll` parse the URL and the code. The body is parsed by the extractor
/// before those checks, but nothing is contacted, signed, or written until all three pass.
///
/// The answer is the device id and nothing else: the console token a registration returns is written
/// to disk and never echoed.
pub(super) async fn enroll_from_panel(
    State(app): State<AppState>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    method: Method,
    uri: Uri,
    Json(raw_body): Json<serde_json::Value>,
) -> Response {
    if !peer.ip().is_loopback() {
        return error_response(StatusCode::FORBIDDEN, "loopback_only", None);
    }
    let request: PanelEnroll = match serde_json::from_value(raw_body.clone()) {
        Ok(request) => request,
        Err(error) => {
            return error_response(
                StatusCode::UNPROCESSABLE_ENTITY,
                "invalid_body",
                Some(error.to_string()),
            )
        }
    };
    let binding = page_api_binding_body(&method, &uri, Some(&raw_body));
    if !app.panel_authorized_or_principal(&headers, &binding) {
        return error_response(StatusCode::FORBIDDEN, "unauthorized", None);
    }

    let invocation = crate::enroll::EnrollInvocation {
        console_url: request.console_url,
        code: request.code,
        data: app.data.clone(),
        force: request.force.unwrap_or(false),
        allow_plaintext: request.allow_plaintext.unwrap_or(false),
    };
    match crate::enroll::enroll(&invocation).await {
        Ok(enrollment) => {
            // The app builds its console link at boot. Under the launcher, exit so the supervisor
            // restarts it with the link that was just written; standalone, say so instead of dying.
            //
            // The answer is built before the hook is asked. The hook's delay is what lets the tiny
            // response reach the page; the handler cannot observe the body's flush itself, so the
            // delay is the stated mechanism, not a guarantee.
            let restarting = app.supervised;
            let answer = Json(serde_json::json!({ "id": enrollment.id, "restarting": restarting }))
                .into_response();
            if restarting {
                (app.restart)();
            }
            answer
        }
        // The operator reads the device's own sentence; the panel invents none.
        Err(error) => sentence_response(StatusCode::BAD_REQUEST, &error.to_string()),
    }
}
/// The rendered panel's enrollment form. A browser form cannot set the JSON route's header, so the
/// token travels in a hidden field; `force` and `allow_plaintext` are checkboxes, whose submitted
/// value is `on` (or absent), not a JSON boolean.
#[derive(Deserialize, Serialize)]
pub(super) struct PanelEnrollForm {
    /// Optional so a missing field is the page's `usage` banner, not axum's plain 422: every
    /// failure of this form has a redirect to explain it.
    console_url: Option<String>,
    code: Option<String>,
    force: Option<String>,
    allow_plaintext: Option<String>,
    /// This boot's panel token, rendered into the form. A cross-site page cannot read it.
    panel_token: Option<String>,
}
/// `POST /panel/enroll`: the form half of `/api/enroll`, with the same gates and the same
/// [`crate::enroll::enroll`] call. The answer is a redirect, not a body, so a reload cannot repeat
/// the write and the page remains a server-rendered read.
pub(super) async fn enroll_from_panel_form(
    State(app): State<AppState>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    method: Method,
    uri: Uri,
    Form(form): Form<PanelEnrollForm>,
) -> Response {
    if !peer.ip().is_loopback() {
        return error_response(StatusCode::FORBIDDEN, "loopback_only", None);
    }
    let form_value = serde_json::to_value(&form).unwrap_or(serde_json::Value::Null);
    let binding = page_api_binding_body(&method, &uri, Some(&form_value));
    let authorized = app.panel_authorized(&headers)
        || form
            .panel_token
            .as_deref()
            .is_some_and(|presented| app.panel_token_matches(presented))
        || app.panel_principal_admitted(&headers, &binding);
    if !authorized {
        return error_response(StatusCode::FORBIDDEN, "unauthorized", None);
    }

    let console_url = form.console_url.as_deref().unwrap_or("").trim().to_owned();
    let code = form.code.as_deref().unwrap_or("").trim().to_owned();
    if console_url.is_empty() || code.is_empty() {
        return Redirect::to("/console-app?error=usage").into_response();
    }

    let invocation = crate::enroll::EnrollInvocation {
        console_url,
        code,
        data: app.data.clone(),
        force: checked(form.force.as_deref()),
        allow_plaintext: checked(form.allow_plaintext.as_deref()),
    };
    match crate::enroll::enroll(&invocation).await {
        Ok(_) => {
            // The answer is built before the hook is asked, exactly like `/api/enroll`: the hook's
            // delay is what lets the browser receive the redirect and issue the follow-up GET.
            let restarting = app.supervised;
            let response = Redirect::to("/console-app?enrolled=1").into_response();
            if restarting {
                (app.restart)();
            }
            response
        }
        Err(error) => {
            Redirect::to(&format!("/console-app?error={}", enroll_error_code(&error))).into_response()
        }
    }
}

/// A checkbox's form value: present and not an explicit off value. The page submits `on`; `0` and
/// `false` are the spellings a hand-written client might send.
fn checked(value: Option<&str>) -> bool {
    value.is_some_and(|value| {
        let value = value.trim();
        !value.is_empty() && value != "0" && !value.eq_ignore_ascii_case("false")
    })
}
/// The stable code a failed form enrollment redirects with. The page maps the code to a sentence;
/// `/api/enroll` keeps returning `EnrollError`'s own Display text unchanged.
fn enroll_error_code(error: &crate::enroll::EnrollError) -> &'static str {
    use crate::enroll::EnrollError;

    match error {
        EnrollError::Bootstrap(_) => "bootstrap",
        EnrollError::Usage => "usage",
        EnrollError::BadUrl(_) => "bad_url",
        EnrollError::DataDir { .. } => "data_dir",
        EnrollError::Identity(_) => "identity",
        EnrollError::Console { .. } => "console_unreachable",
        EnrollError::Status { .. } => "console_status",
        EnrollError::Refused { .. } => "console_refused",
        EnrollError::BadResponse { .. } => "bad_response",
        EnrollError::ConsoleFile { .. } => "console_file",
        EnrollError::TokenConflict { .. } => "token_conflict",
        EnrollError::Credential(_) => "bad_credential",
        EnrollError::NoConsoleKey => "no_console_key",
        EnrollError::Write { .. } => "write",
        #[cfg(windows)]
        EnrollError::Protect { .. } => "protect",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_checkbox_is_true_when_present_and_false_when_absent() {
        assert!(!checked(None));
        assert!(!checked(Some("")));
        assert!(!checked(Some("0")));
        assert!(!checked(Some("false")));
        assert!(checked(Some("on")));
        assert!(checked(Some("1")));
    }
}
