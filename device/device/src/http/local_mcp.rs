//! The local page's same-origin MCP door: one raw JSON-RPC request in, one raw JSON-RPC response
//! out.
//!
//! `POST /api/local/mcp` is the page's own tool channel (design §4): the six machine tabs call the
//! same tools an AI client calls on `/mcp`, without an install token. The loopback listener and the
//! same-origin browser gate are the proof; the caller is the install owner, exactly as on `/mcp`.
//!
//! The JSON-RPC frame is the one [`DeviceServer`] already answers for the other raw doors (the
//! mesh peer and the entry's self-device bridge): this module only parses one request, hands it to
//! the shared router as the owner, and writes the one response. No second MCP implementation lives
//! here, and no session state is kept: the page posts one request per call.

use std::sync::Arc;

use axum::body::Bytes;
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::Json;
use serde_json::{json, Value};

use crate::mcp::{Caller, DeviceServer};

/// JSON-RPC 2.0 parse error, for a body that is not JSON at all.
const PARSE_ERROR: i32 = -32700;
/// JSON-RPC 2.0 invalid request, for a JSON value that is not one request object.
const INVALID_REQUEST: i32 = -32600;

/// `POST /api/local/mcp`: answer one raw JSON-RPC request as this machine's owner.
///
/// The route is mounted on the local browser gate (loopback peer, loopback `Host`, same-origin on
/// `POST`) with the same 8 MiB body bound `/mcp` applies, so neither a remote peer nor a cross-site
/// page can make the device act. A valid request always answers `200` with a
/// JSON-RPC 2.0 document; a capability or authorization refusal is the router's own `result` or
/// `error` inside that document. Only a body that never became one request (malformed JSON or a
/// non-object) is refused with `400` and a JSON-RPC error, and an over-limit body is `413` from the
/// shared body limit before parsing.
pub(super) async fn local_mcp_call(server: Arc<DeviceServer>, body: Bytes) -> Response {
    let request: Value = match serde_json::from_slice(&body) {
        Ok(request) => request,
        Err(_) => return rpc_failure(StatusCode::BAD_REQUEST, PARSE_ERROR, "Parse error"),
    };
    let Some(object) = request.as_object() else {
        return rpc_failure(StatusCode::BAD_REQUEST, INVALID_REQUEST, "Invalid Request");
    };
    // A JSON-RPC notification (`id` absent) has no response; accept it like the MCP door does.
    // The page's calls are all requests, so this only keeps the door honest to the protocol.
    if !object.contains_key("id") {
        return StatusCode::ACCEPTED.into_response();
    }
    // The local page's door is the panel holder: never an AI client, never auto-task.
    let answer = server.handle(&request, Caller::Panel).await;
    (StatusCode::OK, Json(answer)).into_response()
}

fn rpc_failure(status: StatusCode, code: i32, message: &str) -> Response {
    (
        status,
        Json(json!({
            "jsonrpc": "2.0",
            "id": null,
            "error": { "code": code, "message": message },
        })),
    )
        .into_response()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::http::tests::{fixture, get, send, token_hex};
    use axum::body::Body;
    use axum::extract::ConnectInfo;
    use axum::http::{header, Request};
    use serde_json::json;
    use std::net::SocketAddr;
    use tower::ServiceExt;

    /// A POST to `/api/local/mcp` carrying the same-origin fetch metadata a browser sends.
    fn same_origin_post(body: &Value) -> Request<Body> {
        Request::builder()
            .method("POST")
            .uri("/api/local/mcp")
            .header(header::CONTENT_TYPE, "application/json")
            .header("sec-fetch-site", "same-origin")
            .body(Body::from(body.to_string()))
            .expect("the request builds")
    }

    fn jsonrpc(id: u64, method: &str, params: Option<Value>) -> Value {
        let mut request = json!({ "jsonrpc": "2.0", "id": id, "method": method });
        if let Some(params) = params {
            request["params"] = params;
        }
        request
    }

    #[tokio::test]
    async fn the_local_page_mcp_door_answers_raw_json_rpc_without_a_token() {
        let fixture = fixture("local-mcp-raw", Some(&token_hex()));
        fixture
            .store
            .save(&fixture.store.initial())
            .expect("the state saves");

        // `initialize`: the same raw JSON-RPC request `/mcp` takes, answered as one JSON body.
        let (status, answer) = send(
            fixture.app(),
            same_origin_post(&jsonrpc(
                1,
                "initialize",
                Some(json!({
                    "protocolVersion": "2025-06-18",
                    "capabilities": {},
                    "clientInfo": { "name": "page-test", "version": "0.1.0" },
                })),
            )),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{answer}");
        assert_eq!(answer["jsonrpc"], "2.0", "{answer}");
        assert_eq!(answer["id"], 1, "{answer}");
        assert_eq!(
            answer["result"]["protocolVersion"], "2025-06-18",
            "{answer}"
        );
        assert_eq!(
            answer["result"]["serverInfo"]["name"], "summrise-device",
            "{answer}"
        );

        // `ping` and `tools/list` need no session and no handshake.
        let (status, answer) =
            send(fixture.app(), same_origin_post(&jsonrpc(2, "ping", None))).await;
        assert_eq!(status, StatusCode::OK, "{answer}");
        assert_eq!(answer["result"], json!({}), "{answer}");
        let (status, answer) = send(
            fixture.app(),
            same_origin_post(&jsonrpc(3, "tools/list", None)),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{answer}");
        let tools = answer["result"]["tools"]
            .as_array()
            .unwrap_or_else(|| panic!("tools/list returns the catalogue: {answer}"));
        assert!(
            tools.iter().any(|tool| tool["name"] == "terminal.create"),
            "the tool catalogue is the registry's: {answer}"
        );

        // `tools/call` runs the owner's capability and returns the MCP result document: the page
        // reads `result.content[0].text` and `result.isError`, the shape it classifies today.
        let (status, answer) = send(
            fixture.app(),
            same_origin_post(&jsonrpc(
                4,
                "tools/call",
                Some(json!({ "name": "state.get", "arguments": {} })),
            )),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{answer}");
        assert_eq!(answer["result"]["isError"], false, "{answer}");
        let text = answer["result"]["content"][0]["text"]
            .as_str()
            .unwrap_or_else(|| panic!("state.get answers text: {answer}"));
        let state: Value = serde_json::from_str(text).expect("state.get text is JSON");
        assert_eq!(state["health"]["status"], "ok", "{state}");

        // A page call is audited like any other owner call: one begin/end pair in events.jsonl.
        let audit = std::fs::read_to_string(fixture.config.data.join("events.jsonl"))
            .expect("the owner tool call wrote its audit");
        let rows: Vec<Value> = audit
            .lines()
            .map(|line| serde_json::from_str(line).expect("an audit line is JSON"))
            .collect();
        assert_eq!(rows.len(), 2, "{rows:?}");
        assert_eq!(rows[0]["tool"], "state.get", "{rows:?}");
        assert_eq!(rows[0]["event"], "begin", "{rows:?}");
        assert_eq!(rows[1]["event"], "end", "{rows:?}");
        assert_eq!(rows[0]["transport"], "loopback", "{rows:?}");
    }

    #[tokio::test]
    async fn the_local_page_mcp_door_refuses_cross_origin_remote_and_foreign_hosts() {
        let mut fixture = fixture("local-mcp-gate", Some(&token_hex()));
        fixture.config.port = 7737;
        let tool_call = jsonrpc(
            1,
            "tools/call",
            Some(json!({ "name": "state.get", "arguments": {} })),
        );
        let no_audit = || {
            assert!(
                !fixture.config.data.join("events.jsonl").exists(),
                "a refused request never reaches the capability or its audit"
            );
        };

        // Cross-origin browser fetch (local Origin carried on the request): the same-origin gate
        // refuses it before any body is parsed or any capability runs.
        let mut cross_origin = same_origin_post(&tool_call);
        cross_origin.headers_mut().insert(
            header::ORIGIN,
            "http://evil.example".parse().expect("a foreign origin"),
        );
        let (status, answer) = send(fixture.app(), cross_origin).await;
        assert_eq!(status, StatusCode::FORBIDDEN, "{answer}");
        assert_eq!(answer["error"], "origin_not_allowed", "{answer}");
        no_audit();

        // A cross-site fetch that omits Origin: refused by its fetch metadata.
        let mut cross_site = same_origin_post(&tool_call);
        cross_site.headers_mut().insert(
            "sec-fetch-site",
            "cross-site".parse().expect("a fetch-site value"),
        );
        let (status, answer) = send(fixture.app(), cross_site).await;
        assert_eq!(status, StatusCode::FORBIDDEN, "{answer}");
        assert_eq!(answer["error"], "origin_not_allowed", "{answer}");
        no_audit();

        // A non-loopback peer: refused by the outer local gate even with a loopback Host and
        // same-origin metadata.
        let mut remote = same_origin_post(&tool_call);
        remote
            .extensions_mut()
            .insert(ConnectInfo(SocketAddr::from(([192, 0, 2, 10], 23_456))));
        let (status, answer) = send(fixture.app(), remote).await;
        assert_eq!(status, StatusCode::FORBIDDEN, "{answer}");
        assert_eq!(answer["error"], "loopback_only", "{answer}");
        no_audit();

        // A public Host forwarded to the local port: refused with 421.
        let mut foreign = same_origin_post(&tool_call);
        foreign.headers_mut().insert(
            header::HOST,
            "console.example".parse().expect("a foreign host"),
        );
        let (status, answer) = send(fixture.app(), foreign).await;
        assert_eq!(status, StatusCode::MISDIRECTED_REQUEST, "{answer}");
        assert_eq!(answer["error"], "host_not_allowed", "{answer}");
        no_audit();

        // The exact local Origin is accepted (the browser's normal fetch on this origin).
        let mut local = same_origin_post(&tool_call);
        local.headers_mut().remove("sec-fetch-site");
        local.headers_mut().insert(
            header::ORIGIN,
            "http://127.0.0.1:7737".parse().expect("the local origin"),
        );
        let (status, answer) = send(fixture.app(), local).await;
        assert_eq!(status, StatusCode::OK, "{answer}");
        assert_eq!(answer["result"]["isError"], false, "{answer}");
    }

    #[tokio::test]
    async fn the_local_page_mcp_door_is_post_only_bounded_and_json_encoded() {
        let fixture = fixture("local-mcp-shape", Some(&token_hex()));

        // POST only: a GET is method-not-allowed, never a tool call.
        let (status, _) = send(fixture.app(), get("/api/local/mcp", None)).await;
        assert_eq!(status, StatusCode::METHOD_NOT_ALLOWED);

        // Malformed JSON is a JSON-RPC parse error, not a 500 or an empty body.
        let malformed = Request::builder()
            .method("POST")
            .uri("/api/local/mcp")
            .header(header::CONTENT_TYPE, "application/json")
            .header("sec-fetch-site", "same-origin")
            .body(Body::from("{not json"))
            .expect("the request builds");
        let (status, answer) = send(fixture.app(), malformed).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{answer}");
        assert_eq!(answer["error"]["code"], PARSE_ERROR, "{answer}");

        // A JSON value that is not a request object is an invalid request.
        let scalar = Request::builder()
            .method("POST")
            .uri("/api/local/mcp")
            .header(header::CONTENT_TYPE, "application/json")
            .header("sec-fetch-site", "same-origin")
            .body(Body::from("[]"))
            .expect("the request builds");
        let (status, answer) = send(fixture.app(), scalar).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{answer}");
        assert_eq!(answer["error"]["code"], INVALID_REQUEST, "{answer}");

        // The shared MCP body bound applies before parsing (declared ten gigabytes, nothing sent).
        let oversized = Request::builder()
            .method("POST")
            .uri("/api/local/mcp")
            .header(header::CONTENT_TYPE, "application/json")
            .header("sec-fetch-site", "same-origin")
            .header(header::CONTENT_LENGTH, "10000000000")
            .body(Body::empty())
            .expect("the request builds");
        let (status, text) = crate::http::tests::send_raw(fixture.app(), oversized).await;
        assert_eq!(status, StatusCode::PAYLOAD_TOO_LARGE, "{text}");

        // A notification (no id) is accepted with no response body, as the MCP door does.
        let notification = same_origin_post(&json!({
            "jsonrpc": "2.0",
            "method": "notifications/initialized"
        }));
        let response = fixture
            .app()
            .oneshot(notification)
            .await
            .expect("the router answers");
        assert_eq!(response.status(), StatusCode::ACCEPTED);
        let body = axum::body::to_bytes(response.into_body(), 1 << 20)
            .await
            .expect("the body is readable");
        assert!(body.is_empty(), "a notification has no JSON-RPC response");
    }

    #[tokio::test]
    async fn the_local_page_mcp_door_is_the_owners_device_scope_door() {
        let fixture = fixture("local-mcp-owner-txn", Some(&token_hex()));
        fixture
            .store
            .save(&fixture.store.initial())
            .expect("the state saves");
        let app = fixture.app();

        // The page opens a device-scope transaction (purpose only, no session): the owner door
        // allows it, exactly as the install-token `/mcp` door does.
        let (status, answer) = send(
            app.clone(),
            same_origin_post(&jsonrpc(
                1,
                "tools/call",
                Some(json!({ "name": "txn.begin", "arguments": { "purpose": "page work" } })),
            )),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{answer}");
        assert_eq!(answer["result"]["isError"], false, "{answer}");
        let begun: Value = serde_json::from_str(
            answer["result"]["content"][0]["text"]
                .as_str()
                .expect("txn.begin answers text"),
        )
        .expect("txn.begin answers a JSON record");
        let txn = begun["txn"]
            .as_str()
            .unwrap_or_else(|| panic!("txn.begin answers an id: {begun}"))
            .to_owned();

        // A Required, session-less tool rides that device-scope transaction. This is the exact
        // combination the page's non-terminal tabs use: owner authority, no hidden session.
        let (status, answer) = send(
            app.clone(),
            same_origin_post(&jsonrpc(
                2,
                "tools/call",
                Some(json!({
                    "name": "files.write",
                    "arguments": { "path": "page-work.txt", "content": "page work", "txn": txn },
                })),
            )),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{answer}");
        assert_eq!(answer["result"]["isError"], false, "{answer}");
        assert_eq!(
            std::fs::read_to_string(fixture.config.files_root.join("page-work.txt"))
                .expect("the tool wrote the file"),
            "page work"
        );

        let (status, answer) = send(
            app,
            same_origin_post(&jsonrpc(
                3,
                "tools/call",
                Some(json!({ "name": "txn.commit", "arguments": { "txn": txn } })),
            )),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{answer}");
        assert_eq!(answer["result"]["isError"], false, "{answer}");
        let receipt: Value = serde_json::from_str(
            answer["result"]["content"][0]["text"]
                .as_str()
                .expect("txn.commit answers text"),
        )
        .expect("txn.commit answers a JSON receipt");
        assert_eq!(receipt["state"], "committed", "{receipt}");
        assert_eq!(
            receipt["by"]["kind"], "panel",
            "the local page's own door is the panel holder, not the install AI door: {receipt}"
        );
    }

    #[tokio::test]
    async fn the_install_token_mcp_door_still_refuses_callers_without_the_token() {
        let fixture = fixture("local-mcp-token-door", Some(&token_hex()));
        fixture
            .store
            .save(&fixture.store.initial())
            .expect("the state saves");
        let initialize = jsonrpc(
            1,
            "initialize",
            Some(json!({
                "protocolVersion": "2025-06-18",
                "capabilities": {},
                "clientInfo": { "name": "ai-client", "version": "0.1.0" },
            })),
        );

        // `/mcp` is not a browser route: the same-origin metadata the page's door accepts does not
        // open it. Without the install token it is the closed 401, before any MCP handling.
        let without_token = Request::builder()
            .method("POST")
            .uri("/mcp")
            .header(header::CONTENT_TYPE, "application/json")
            .header(header::ACCEPT, "application/json, text/event-stream")
            .body(Body::from(initialize.to_string()))
            .expect("the request builds");
        let (status, answer) = send(fixture.app(), without_token).await;
        assert_eq!(status, StatusCode::UNAUTHORIZED, "{answer}");
        assert_eq!(answer, json!({ "error": "unauthorized" }), "{answer}");

        // With the install token the same raw JSON-RPC request is the existing MCP service's
        // initialize: it binds a session and streams the JSON-RPC response over SSE.
        let with_token = Request::builder()
            .method("POST")
            .uri("/mcp")
            .header(header::CONTENT_TYPE, "application/json")
            .header(header::ACCEPT, "application/json, text/event-stream")
            .header(header::AUTHORIZATION, format!("Bearer {}", token_hex()))
            .body(Body::from(initialize.to_string()))
            .expect("the request builds");
        let response = fixture
            .app()
            .oneshot(with_token)
            .await
            .expect("the router answers");
        assert_eq!(response.status(), StatusCode::OK);
        assert!(
            response.headers().get("mcp-session-id").is_some(),
            "the install-token door still binds an MCP session: {:?}",
            response.headers()
        );
        let body = axum::body::to_bytes(response.into_body(), 1 << 20)
            .await
            .expect("the SSE body is readable");
        let body = String::from_utf8_lossy(&body);
        assert!(
            body.contains("\"jsonrpc\":\"2.0\"") || body.contains("\"jsonrpc\": \"2.0\""),
            "the install-token door still answers JSON-RPC: {body}"
        );
    }
}
