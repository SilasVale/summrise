//! The panel's update form: the rendered "Check for updates now" request.
//!
//! [`panel_update`] is a browser form POST behind the local entry's same-origin gate and asks the
//! scheduler to check now; [`crate::http::router`] mounts it at `/api/panel/update`.

use super::*;

/// The rendered panel's "Check for updates now" form. The body carries no credential; the source
/// and the release policy stay in the scheduler.
#[derive(Deserialize, Serialize, Default)]
pub(super) struct PanelUpdateForm {}

/// `POST /api/panel/update`: ask the scheduler to check now.
///
/// The local gate (loopback peer, loopback Host, same-origin) runs before the handler. The
/// answer is a redirect so a reload does not repeat the request; the scheduler consumes the file
/// within one poll and writes the result into `state.json`, which the Updates card reads. A
/// refusal answers an HTML page with the reason and the way back, because the caller is a
/// browser form.
pub(super) async fn panel_update(
    State(app): State<AppState>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    Form(form): Form<PanelUpdateForm>,
) -> Response {
    if !peer.ip().is_loopback() {
        return error_response(StatusCode::FORBIDDEN, "loopback_only", None);
    }
    let _ = form;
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
            Ok(()) => Redirect::to("/#updates").into_response(),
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
