//! The panel's update form: the rendered "Check for updates now" request.
//!
//! [`panel_update`] gates the browser form like the enrollment form and asks the scheduler to
//! check now; [`crate::http::router`] mounts it at `/api/panel/update`.

use super::*;

/// The rendered panel's "Check for updates now" form. Only the panel token travels; the source and
/// the release policy stay in the scheduler.
#[derive(Deserialize, Serialize)]
pub(super) struct PanelUpdateForm {
    /// This boot's panel token, rendered into the form. A cross-site page cannot read it.
    panel_token: Option<String>,
}

/// `POST /api/panel/update`: ask the scheduler to check now.
///
/// The gates are the enrollment form's: loopback and this boot's panel token. The answer is a
/// redirect so a reload does not repeat the request; the scheduler consumes the file within one
/// poll and writes the result into `state.json`, which the Updates card reads. A refusal answers
/// an HTML page with the reason and the way back, because the caller is a browser form.
pub(super) async fn panel_update(
    State(app): State<AppState>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    method: Method,
    uri: Uri,
    Form(form): Form<PanelUpdateForm>,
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
    let fail = |status: StatusCode, reason: String| {
        (
            status,
            Html(panel::update_error_page(&reason).into_string()),
        )
            .into_response()
    };
    match crate::update_source::UpdateSource::load(&app.data) {
        Ok(Some(_)) => match std::fs::write(
            app.data.join(crate::update_source::REQUEST_FILE),
            b"manual\n",
        ) {
            Ok(()) => Redirect::to("/console-app#updates").into_response(),
            Err(error) => fail(
                StatusCode::INTERNAL_SERVER_ERROR,
                format!("The update request could not be written: {error}."),
            ),
        },
        Ok(None) => fail(
            StatusCode::BAD_REQUEST,
            "No update source is configured on this device.".to_owned(),
        ),
        Err(error) => fail(
            StatusCode::INTERNAL_SERVER_ERROR,
            format!("The update source could not be read: {error}."),
        ),
    }
}
