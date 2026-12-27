//! `POST /api/local/connect`: the page's "copy the complete DSH MCP configuration" action.
//!
//! The local page is the operator boundary (loopback + same-origin gate). It already knows the
//! install token **file** and a read command, but a DSH MCP entry needs the endpoint and the
//! bearer in one pasteable block. This route builds that block on explicit operator action; the
//! plaintext token is returned only to this same-origin local page, never rendered inline by the
//! page and never reachable from an AI door. The response is `no-store`.
//!
//! The route is not an AI door and is not reachable through `/mcp`, `/mcp/all` or the group
//! proxy; it lives inside `browser_routes` beside the other `/api/local/*` page reads.

use std::net::SocketAddr;

use axum::extract::{ConnectInfo, State};
use axum::http::{header, HeaderValue, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::Json;
use serde_json::json;

use super::AppState;

/// `POST /api/local/connect`: `{endpoint, token, config}` for the current local install token.
///
/// The page calls this only when the operator presses the DSH-connect action. A missing install
/// token fails closed (`503 install_token_unavailable`): no configuration is handed out without a
/// usable credential. The `config` is a ready-to-paste DSH `dsh-mcp-client` entry with the 2.2.16
/// client identity headers and `toolLoading: on-demand`; its `X-Summrise-Client-Version` is
/// deliberately omitted (optional in the contract; the DSH profile may add its own).
pub(super) async fn local_connect(
    State(app): State<AppState>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
) -> Response {
    if !peer.ip().is_loopback() {
        return error(StatusCode::FORBIDDEN, "loopback_only");
    }
    let Some(token) = app.token else {
        return error(StatusCode::SERVICE_UNAVAILABLE, "install_token_unavailable");
    };
    let token_hex: String = token.iter().map(|byte| format!("{byte:02x}")).collect();
    let endpoint = format!("http://127.0.0.1:{}/mcp", app.port);
    let config = dsh_config(&endpoint, &token_hex);
    let mut response = Json(json!({
        "endpoint": endpoint,
        "token": token_hex,
        "config": config,
    }))
    .into_response();
    response
        .headers_mut()
        .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    response
}

/// The DSH `dsh-mcp-client` entry: one complete block the operator can paste into a profile.
///
/// The headers are the 2.2.16 hard-contract identity; `toolLoading: on-demand` keeps the 38-tool
/// core profile out of every prompt until the agent loads the tools it needs. The token is hex,
/// so embedding it in a single-quoted YAML scalar needs no escaping.
fn dsh_config(endpoint: &str, token_hex: &str) -> String {
    format!(
        "- id: mcp-summrise-local\n  name: '@deepseek-ai/dsh-mcp-client'\n  config:\n    serverName: summrise\n    transport: streamable-http\n    url: {endpoint}\n    headers:\n      Authorization: 'Bearer {token_hex}'\n      X-Summrise-Client-Id: dsh-local\n      X-Summrise-Client-Name: DeepSeek Harness\n    toolLoading: on-demand\n    toolCallTimeoutMs: 120000\n"
    )
}

fn error(status: StatusCode, code: &'static str) -> Response {
    (status, Json(json!({ "error": code }))).into_response()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::http::tests::{fixture, send, token_hex, Fixture};
    use axum::body::Body;
    use axum::http::Request;

    fn post_connect(peer: [u8; 4], same_origin: bool) -> Request<Body> {
        let mut builder = Request::builder()
            .method("POST")
            .uri("/api/local/connect")
            .header(header::CONTENT_TYPE, "application/json");
        if same_origin {
            builder = builder.header("sec-fetch-site", "same-origin");
        } else {
            builder = builder.header("sec-fetch-site", "cross-site");
        }
        let mut request = builder.body(Body::from("{}")).expect("the request builds");
        request
            .extensions_mut()
            .insert(ConnectInfo(SocketAddr::from((peer, 23456))));
        request
    }

    fn connect_fixture(label: &str) -> Fixture {
        fixture(label, Some(&token_hex()))
    }

    #[tokio::test]
    async fn connect_returns_the_complete_dsh_config_for_this_install_token() {
        let fixture = connect_fixture("connect-dsh-config");
        let app = fixture.app();
        let (status, body) = send(app, post_connect([127, 0, 0, 1], true)).await;
        assert_eq!(status, StatusCode::OK, "{body}");
        assert_eq!(body["endpoint"], "http://127.0.0.1:0/mcp");
        assert_eq!(body["token"], token_hex());
        let config = body["config"].as_str().expect("config string");
        assert!(config.contains("url: http://127.0.0.1:0/mcp"), "{config}");
        assert!(
            config.contains(&format!("Bearer {}", token_hex())),
            "{config}"
        );
        assert!(
            config.contains("X-Summrise-Client-Id: dsh-local"),
            "{config}"
        );
        assert!(
            config.contains("X-Summrise-Client-Name: DeepSeek Harness"),
            "{config}"
        );
        assert!(config.contains("toolLoading: on-demand"), "{config}");
    }

    #[tokio::test]
    async fn connect_requires_a_usable_install_token() {
        let fixture = fixture("connect-dsh-no-token", None);
        let app = fixture.app();
        let (status, body) = send(app, post_connect([127, 0, 0, 1], true)).await;
        assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE, "{body}");
        assert_eq!(body["error"], "install_token_unavailable");
    }

    #[tokio::test]
    async fn connect_is_loopback_and_same_origin_only() {
        let fixture = connect_fixture("connect-dsh-gates");
        let (status, body) = send(fixture.app(), post_connect([10, 1, 2, 3], true)).await;
        assert_eq!(status, StatusCode::FORBIDDEN, "{body}");
        let (status, body) = send(fixture.app(), post_connect([127, 0, 0, 1], false)).await;
        assert_eq!(status, StatusCode::FORBIDDEN, "{body}");
    }
}
