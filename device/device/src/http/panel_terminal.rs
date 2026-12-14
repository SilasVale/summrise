//! The panel's Terminal controls: create, write, resize, read and close one PTY session.
//!
//! Each door is loopback plus this boot's panel token (or a verified C1 principal), and each
//! operation runs as a panel-owned audited call. The router in [`crate::http`] mounts the
//! handlers; the shared [`crate::http::panel_not_audited`] refusal stays beside the other panel
//! routes because non-terminal panel doors answer it too.

use super::*;

pub(super) async fn panel_terminal_create(
    State(app): State<AppState>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    method: Method,
    uri: Uri,
    Json(raw_body): Json<serde_json::Value>,
) -> Response {
    let body: PanelTerminalCreate = match serde_json::from_value(raw_body.clone()) {
        Ok(body) => body,
        Err(error) => {
            return error_response(
                StatusCode::UNPROCESSABLE_ENTITY,
                "invalid_body",
                Some(error.to_string()),
            )
        }
    };
    let binding = page_api_binding_body(&method, &uri, Some(&raw_body));
    if !panel_terminal_allowed(&app, peer, &headers, &binding) {
        return error_response(StatusCode::FORBIDDEN, "panel_only", None);
    }
    let kind = match terminal::Kind::parse(&body.kind) {
        Ok(kind) => kind,
        Err(error) => {
            return error_response(
                StatusCode::BAD_REQUEST,
                "invalid_kind",
                Some(error.to_string()),
            )
        }
    };
    let target = match kind {
        terminal::Kind::Pty => terminal::CreateTarget::Pty {
            shell: body.shell.as_deref(),
        },
        terminal::Kind::Serial => {
            let Some(port) = body.port.as_deref().filter(|port| !port.is_empty()) else {
                return error_response(
                    StatusCode::BAD_REQUEST,
                    "serial_needs_port",
                    Some("kind serial needs a port, e.g. COM3".to_owned()),
                );
            };
            let mut serial = terminal::SerialTarget::new(port);
            if let Some(baud) = body.baud {
                serial.baud = baud;
            }
            terminal::CreateTarget::Serial(serial)
        }
        terminal::Kind::Ssh => {
            return error_response(
                StatusCode::BAD_REQUEST,
                "ssh_not_in_panel",
                Some("the panel opens ptys and serial lines only".to_owned()),
            )
        }
    };
    let call = match panel_call_begin(&app, "terminal.create", None).await {
        Ok(call) => call,
        Err(error) => return error.response(),
    };
    match app
        .terminal
        .create(Holder::panel(), None, target, 24, 80)
        .await
    {
        Ok(id) => {
            panel_call_end(&app, call, None).await;
            Json(serde_json::json!({
                "id": id.as_str(),
                "kind": kind.as_str(),
            }))
            .into_response()
        }
        Err(error) => {
            panel_call_end(&app, call, Some("refused")).await;
            error_response(
                StatusCode::BAD_REQUEST,
                "terminal_create_refused",
                Some(error.to_string()),
            )
        }
    }
}

pub(super) async fn panel_terminal_write(
    State(app): State<AppState>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    method: Method,
    uri: Uri,
    axum::extract::Path(id): axum::extract::Path<String>,
    Json(raw_body): Json<serde_json::Value>,
) -> Response {
    let body: PanelTerminalWrite = match serde_json::from_value(raw_body.clone()) {
        Ok(body) => body,
        Err(error) => {
            return error_response(
                StatusCode::UNPROCESSABLE_ENTITY,
                "invalid_body",
                Some(error.to_string()),
            )
        }
    };
    let binding = page_api_binding_body(&method, &uri, Some(&raw_body));
    if !panel_terminal_allowed(&app, peer, &headers, &binding) {
        return error_response(StatusCode::FORBIDDEN, "panel_only", None);
    }
    let Some(id) = terminal::SessionId::parse(&id) else {
        return error_response(StatusCode::BAD_REQUEST, "invalid_session", None);
    };
    let call = match panel_call_begin(&app, "terminal.write", Some(&id)).await {
        Ok(call) => call,
        Err(error) => return error.response(),
    };
    match app.terminal.write(&id, body.data.as_bytes()).await {
        Ok(written) => {
            panel_call_end(&app, call, None).await;
            Json(serde_json::json!({ "written": written })).into_response()
        }
        Err(error) => {
            panel_call_end(&app, call, Some("refused")).await;
            error_response(
                StatusCode::BAD_REQUEST,
                "terminal_write_refused",
                Some(error.to_string()),
            )
        }
    }
}

/// `POST /api/terminal/:id/resize`: the browser's grid, so a full-screen program draws correctly.
pub(super) async fn panel_terminal_resize(
    State(app): State<AppState>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    method: Method,
    uri: Uri,
    axum::extract::Path(id): axum::extract::Path<String>,
    Json(raw_body): Json<serde_json::Value>,
) -> Response {
    let body: PanelTerminalResize = match serde_json::from_value(raw_body.clone()) {
        Ok(body) => body,
        Err(error) => {
            return error_response(
                StatusCode::UNPROCESSABLE_ENTITY,
                "invalid_body",
                Some(error.to_string()),
            )
        }
    };
    let binding = page_api_binding_body(&method, &uri, Some(&raw_body));
    if !panel_terminal_allowed(&app, peer, &headers, &binding) {
        return error_response(StatusCode::FORBIDDEN, "panel_only", None);
    }
    let Some(id) = terminal::SessionId::parse(&id) else {
        return error_response(StatusCode::BAD_REQUEST, "invalid_session", None);
    };
    let call = match panel_call_begin(&app, "terminal.resize", Some(&id)).await {
        Ok(call) => call,
        Err(error) => return error.response(),
    };
    match app.terminal.resize(&id, body.rows, body.cols).await {
        Ok(()) => {
            panel_call_end(&app, call, None).await;
            Json(serde_json::json!({ "resized": true })).into_response()
        }
        Err(error) => {
            panel_call_end(&app, call, Some("refused")).await;
            error_response(
                StatusCode::BAD_REQUEST,
                "terminal_resize_refused",
                Some(error.to_string()),
            )
        }
    }
}

/// The panel's read answer: the lossy text, and the bytes a terminal replays.
///
/// Both are always present so a client chooses: `text` is what a person reads in a log, and
/// `data_base64` is what an emulator must be fed, because a multi-byte character split by the
/// cursor is two U+FFFD in the text and intact in the bytes.
fn panel_read_answer(answer: &terminal::ReadAnswer) -> serde_json::Value {
    serde_json::json!({
        "text": String::from_utf8_lossy(&answer.data),
        "data_base64": base64::Engine::encode(
            &base64::engine::general_purpose::STANDARD,
            &answer.data,
        ),
        "cursor": answer.cursor,
        "alive": answer.alive,
        "exit_code": answer.end.exit_code,
        "signal": answer.end.signal,
    })
}

pub(super) async fn panel_terminal_read(
    State(app): State<AppState>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    method: Method,
    uri: Uri,
    axum::extract::Path(id): axum::extract::Path<String>,
    Query(query): Query<PanelTerminalRead>,
) -> Response {
    let binding = page_api_binding(&method, &uri);
    if !panel_terminal_allowed(&app, peer, &headers, &binding) {
        return error_response(StatusCode::FORBIDDEN, "panel_only", None);
    }
    let Some(id) = terminal::SessionId::parse(&id) else {
        return error_response(StatusCode::BAD_REQUEST, "invalid_session", None);
    };
    let call = match panel_call_begin(&app, "terminal.read", Some(&id)).await {
        Ok(call) => call,
        Err(error) => return error.response(),
    };
    let wait = Duration::from_millis(query.wait_ms.unwrap_or(0).min(30_000));
    match app
        .terminal
        .read_wait(&id, query.cursor.unwrap_or(0), wait)
        .await
    {
        Ok(answer) => {
            panel_call_end(&app, call, None).await;
            Json(panel_read_answer(&answer)).into_response()
        }
        Err(error) => {
            panel_call_end(&app, call, Some("refused")).await;
            error_response(
                StatusCode::BAD_REQUEST,
                "terminal_read_refused",
                Some(error.to_string()),
            )
        }
    }
}

pub(super) async fn panel_terminal_close(
    State(app): State<AppState>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    method: Method,
    uri: Uri,
    axum::extract::Path(id): axum::extract::Path<String>,
) -> Response {
    let binding = page_api_binding(&method, &uri);
    if !panel_terminal_allowed(&app, peer, &headers, &binding) {
        return error_response(StatusCode::FORBIDDEN, "panel_only", None);
    }
    let Some(id) = terminal::SessionId::parse(&id) else {
        return error_response(StatusCode::BAD_REQUEST, "invalid_session", None);
    };
    let call = match panel_call_begin(&app, "terminal.close", Some(&id)).await {
        Ok(call) => call,
        Err(error) => return error.response(),
    };
    match app.terminal.close(&id).await {
        Ok(()) => {
            // The transaction ends here too: the close is this request's operation, and
            // The final registry release keeps the snapshot when the session is gone.
            panel_call_end(&app, call, None).await;
            Json(serde_json::json!({ "closed": true })).into_response()
        }
        Err(error) => {
            panel_call_end(&app, call, Some("refused")).await;
            error_response(
                StatusCode::BAD_REQUEST,
                if matches!(&error, terminal::PtyError::UnknownSession { .. }) {
                    "unknown_session"
                } else {
                    "terminal_close_refused"
                },
                Some(error.to_string()),
            )
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    use serde_json::json;

    use crate::capabilities::terminal;

    #[test]
    fn panel_terminal_read_projects_live_and_ended_snapshot_facts() {
        for (alive, exit_code, signal) in [
            (true, None, None),
            (false, Some(7), None),
            (false, None, Some("SIGTERM")),
            (false, None, None),
        ] {
            let answer = terminal::ReadAnswer {
                data: b"same snapshot\n".to_vec(),
                cursor: 73,
                alive,
                end: terminal::EndFacts {
                    exit_code,
                    signal: signal.map(str::to_owned),
                },
            };
            let wire = panel_read_answer(&answer);
            assert_eq!(
                wire["alive"],
                json!(alive),
                "the snapshot's liveness must reach the view"
            );
            assert_eq!(wire.get("exit_code"), Some(&json!(exit_code)));
            assert_eq!(wire.get("signal"), Some(&json!(signal)));
            assert_eq!(wire["cursor"], 73);
            assert_eq!(wire["text"], "same snapshot\n");
        }
    }

    #[test]
    fn a_split_character_survives_the_read_answer_as_bytes() {
        // Two reads whose boundary falls inside one three-byte character. The text fields are
        // lossy on purpose (an operator reading a log wants words, not bytes), and the base64
        // fields are what a terminal replays: joined, they are the character again.
        let character = "中".as_bytes();
        let first = panel_read_answer(&terminal::ReadAnswer {
            data: character[..1].to_vec(),
            cursor: 1,
            alive: true,
            end: terminal::EndFacts::default(),
        });
        let second = panel_read_answer(&terminal::ReadAnswer {
            data: character[1..].to_vec(),
            cursor: 3,
            alive: true,
            end: terminal::EndFacts::default(),
        });
        assert!(
            first["text"].as_str().expect("text").contains('\u{fffd}'),
            "the split half is the replacement character in the text"
        );
        let mut joined = Vec::new();
        for answer in [&first, &second] {
            let encoded = answer["data_base64"].as_str().expect("the bytes");
            joined.extend(
                base64::Engine::decode(&base64::engine::general_purpose::STANDARD, encoded)
                    .expect("valid base64"),
            );
        }
        assert_eq!(joined, character, "the bytes rejoin into the character");
        assert_eq!(second["cursor"].as_u64(), Some(3));
    }
}
