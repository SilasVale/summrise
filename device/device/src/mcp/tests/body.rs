use super::super::*;
use super::fixture::*;
use super::helpers::*;

#[tokio::test]
async fn a_body_over_the_limit_is_refused_before_any_parse() {
    let device = start("mcp-body-limit").await;
    let mut client = Client::authorized(&device);
    client.initialize().await;

    // The marker is the side effect the refused call would have made.
    let marker = device.config.files_root.join("too-big.txt");
    let refused = client
        .try_post(json!({
            "jsonrpc": "2.0",
            "id": 99,
            "method": "tools/call",
            "params": {
                "name": "files.write",
                "arguments": {
                    "path": "too-big.txt",
                    "content": "x".repeat(MAX_BODY_BYTES + 1),
                }
            }
        }))
        .await;

    match refused {
        Ok(response) => assert_eq!(
            response.status(),
            StatusCode::PAYLOAD_TOO_LARGE,
            "an oversized body is refused as 413"
        ),
        Err(error) => {
            // Windows reports the same refusal as a transport abort: the server answers and
            // closes while the client is still writing the 9 MiB request. The Linux contract
            // stays pinned to the 413 response.
            #[cfg(windows)]
            assert!(
                error.is_request() || error.is_connect() || error.is_body(),
                "the abort is the refusal's transport report, not a timeout or a builder error: {error}"
            );
            #[cfg(not(windows))]
            panic!("the MCP server answers 413 on Linux: {error}");
        }
    }

    assert!(
        !marker.exists(),
        "the capability never ran: {} must not exist",
        marker.display()
    );
    assert!(
        audit_lines(&device).is_empty(),
        "not even a begin line exists: rmcp never parsed the request"
    );
}
#[tokio::test]
async fn an_oversized_content_length_is_refused_without_reading_the_body() {
    let device = start("mcp-content-length").await;
    // Ten gigabytes declared, zero bytes sent: the refusal must come from the header alone.
    let declared = 10_u64 * 1024 * 1024 * 1024;
    let app = crate::http::router::test_gate_compat(crate::http::router::router(
        &device.config,
        Store::new(
            &device.config.install,
            &device.config.data,
            device.config.release(),
        ),
    ));
    let request = Request::builder()
        .method("POST")
        .uri("/mcp")
        .header(header::CONTENT_TYPE, "application/json")
        .header(AUTHORIZATION, format!("Bearer {}", token_hex()))
        .header(header::CONTENT_LENGTH, declared.to_string())
        .body(Body::empty())
        .expect("the request builds");

    let response = app.oneshot(request).await.expect("the router answers");

    assert_eq!(
        response.status(),
        StatusCode::PAYLOAD_TOO_LARGE,
        "a declared body over the cap is refused from the header"
    );
    assert!(audit_lines(&device).is_empty());
}
