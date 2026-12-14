//! The `http.request` half of the entry tests: the dispatch, refusal and reply-shape
//! pins for the http door (C3-4 S2).
//!
//! These tests live beside the door they pin instead of in [`super::tests`]; the
//! shared fixtures (`console`, `minted_assertion`, `http_call`, ...) stay there and
//! are lent to this module at `pub(super)`.

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use axum::http::{header, HeaderMap};
    use axum::Router;
    use serde_json::{json, Value};
    use summrise_protocol::{
        EntryCall, EntryReply, ENTRY_OP_HTTP_REQUEST, MAX_ENTRY_HTTP_REPLY_BYTES,
    };

    use super::super::handler;
    use super::super::http_dispatch::{
        base64_encode, entry_reply_body, http_dispatch, http_header_forwarded, reply_headers,
    };
    use super::super::tests::{caller_id, console, http_call, minted_assertion, NOW};
    use super::super::verify_assertion;

    // --- C3-4 S2 RED tests (cont-c34-s2) -------------------------------------
    // These pin only the contract the merged S1 wire format and the golden
    // fixture decide: dispatch through the real router under the verified
    // assertion, the `entry.reply.v1` reply shape, the closed refusal codes
    // `verify_assertion` already returns, and undecodable `body_b64`.
    // The remaining rulings (route classification, header allowlists, the single
    // audit row, truncation) are pinned by the tests further below.

    /// One inner `entry.request.v1` body, field-for-field as S1 validates it.
    fn http_body(assertion: &str, body_b64: Option<&str>) -> Value {
        http_call(
            assertion,
            "GET",
            "fleet.list",
            "/fleet",
            body_b64,
            "0123456789abcdef0123456789abcdef",
        )
    }

    #[tokio::test]
    async fn an_http_entry_request_is_dispatched_through_the_router_with_the_verified_assertion() {
        let (console, _dir) = console();
        let handler = handler(console.router(), console.app(), true);
        let assertion = minted_assertion(&handler).await;
        let reply = handler(
            caller_id(),
            EntryCall::new(
                summrise_protocol::ENTRY_OP_HTTP_REQUEST,
                http_body(&assertion, None),
            ),
        )
        .await;
        assert!(
            reply.ok,
            "a valid http entry request is answered: {reply:?}"
        );
        assert_eq!(reply.body["schema"], "entry.reply.v1");
        assert_eq!(reply.body["status"], 200);
        assert_eq!(reply.body["truncated"], false);
        let content_type = reply.body["headers"]["content-type"]
            .as_str()
            .expect("the fixture reply carries content-type");
        assert!(
            content_type.contains("application/json"),
            "fleet.list answers JSON: {content_type}"
        );
        // An empty fleet answers `[]`, whose padded base64 is `W10=`.
        assert_eq!(reply.body["body_b64"], "W10=");
    }

    #[tokio::test]
    async fn an_http_entry_request_with_a_forged_assertion_is_refused_and_signs_nothing() {
        let (console, _dir) = console();
        let handler = handler(console.router(), console.app(), true);
        let assertion = minted_assertion(&handler).await;
        let mut forged: Value = serde_json::from_str(&assertion).expect("an envelope");
        let signature = forged["signature"]
            .as_str()
            .expect("a signature")
            .to_owned();
        let (first, rest) = signature.split_at(1);
        let flipped = format!("{}{rest}", if first == "0" { "1" } else { "0" });
        forged["signature"] = Value::String(flipped);
        let reply = handler(
            caller_id(),
            EntryCall::new(
                summrise_protocol::ENTRY_OP_HTTP_REQUEST,
                http_body(&forged.to_string(), None),
            ),
        )
        .await;
        assert_eq!(reply, EntryReply::refused("bad_assertion"));
    }

    #[tokio::test]
    async fn an_http_entry_request_with_undecodable_body_b64_is_malformed() {
        let (console, _dir) = console();
        let handler = handler(console.router(), console.app(), true);
        let assertion = minted_assertion(&handler).await;
        let reply = handler(
            caller_id(),
            EntryCall::new(
                summrise_protocol::ENTRY_OP_HTTP_REQUEST,
                http_body(&assertion, Some("!!not-base64!!")),
            ),
        )
        .await;
        assert_eq!(reply, EntryReply::refused("malformed"));
    }

    // --- C3-4 S2 refusal-path tests (lead rulings Q1/Q2/Q3/Q4/Q5/Q6) -----------

    /// Q1: the claimed route must be the route this console itself classifies for the
    /// method+path - a well-formed claim naming a different route is refused, and the
    /// C3-3 browser-auth flow is not on the http forwardable face at all.
    #[tokio::test]
    async fn an_http_request_whose_claimed_route_disagrees_with_the_path_is_refused() {
        let (console, _dir) = console();
        let handler = handler(console.router(), console.app(), true);
        let assertion = minted_assertion(&handler).await;
        // `/tokens` classifies as tokens.list, whatever the claim says.
        let reply = handler(
            caller_id(),
            EntryCall::new(
                ENTRY_OP_HTTP_REQUEST,
                http_call(
                    &assertion,
                    "GET",
                    "fleet.list",
                    "/tokens",
                    None,
                    "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
                ),
            ),
        )
        .await;
        assert_eq!(reply, EntryReply::refused("route_mismatch"));
        // `auth.login` is a bootstrap operation, never an http forward.
        let reply = handler(
            caller_id(),
            EntryCall::new(
                ENTRY_OP_HTTP_REQUEST,
                http_call(
                    &assertion,
                    "POST",
                    "auth.login",
                    "/auth",
                    None,
                    "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb",
                ),
            ),
        )
        .await;
        assert_eq!(reply, EntryReply::refused("route_mismatch"));
    }

    /// R8 (N9): `activity.shot` is on the forwardable closed set, so its claim reaches the
    /// router and its PNG comes back whole; the C3_6 streaming rows are not forwardable through
    /// `http.request`, so impersonating them is still a mismatch.
    #[tokio::test]
    async fn an_activity_shot_http_request_is_forwarded_and_streaming_rows_are_not() {
        let (console, _dir) = console();
        let app = console.app();
        let handler = handler(console.router(), Arc::clone(&app), true);
        let assertion = minted_assertion(&handler).await;
        // A scripted inner router: the real shot handler reads the capture store, so the
        // dispatch seam is proven with the same path answering a known PNG.
        let png = b"\x89PNG\r\n\x1a\nscripted-inner";
        let scripted = Router::new().route(
            "/activity/shot/:device/:id",
            axum::routing::get(|| async {
                (
                    [(header::CONTENT_TYPE, "image/png")],
                    axum::body::Bytes::from_static(png),
                )
            }),
        );
        let request_id = "eeeeeeeeeeeeeeeeeeeeeeeeeeeeeeee";
        let (reply, actor) = http_dispatch(
            &scripted,
            &app,
            &http_call(
                &assertion,
                "GET",
                "activity.shot",
                "/activity/shot/dev1/id1",
                None,
                request_id,
            ),
        )
        .await;
        assert!(reply.ok, "the shot row forwards: {reply:?}");
        assert_eq!(reply.body["schema"], "entry.reply.v1");
        assert_eq!(reply.body["status"], 200);
        assert_eq!(reply.body["truncated"], false);
        assert_eq!(reply.body["headers"]["content-type"], "image/png");
        assert!(actor.is_some(), "the assertion verified");
        let delivered =
            crate::captures::decode_base64(reply.body["body_b64"].as_str().expect("body_b64"))
                .expect("the scripted PNG decodes");
        assert_eq!(delivered, png);

        for route in ["terminal.stream", "events.stream", "ops.frames"] {
            let (reply, _) = http_dispatch(
                &scripted,
                &app,
                &http_call(
                    &assertion,
                    "GET",
                    route,
                    "/activity/shot/dev1/id1",
                    None,
                    request_id,
                ),
            )
            .await;
            assert_eq!(reply, EntryReply::refused("route_mismatch"), "{route}");
        }
    }

    /// Q2: set-cookie (and authorization, and any non-allowlisted header) never crosses
    /// in a reply; allowlisted headers do. Dropping a header is not a refusal.
    #[test]
    fn reply_headers_carry_the_allowlist_and_drop_set_cookie() {
        let mut headers = HeaderMap::new();
        headers.insert("content-type", "application/json".parse().unwrap());
        headers.insert("etag", "\"v1\"".parse().unwrap());
        headers.insert("location", "/next".parse().unwrap());
        headers.insert("set-cookie", "session=d0notforward".parse().unwrap());
        headers.insert("authorization", "Bearer d0notforward".parse().unwrap());
        headers.insert("x-custom", "d0notforward".parse().unwrap());
        let filtered = reply_headers(&headers);
        assert_eq!(filtered["content-type"], "application/json");
        assert_eq!(filtered["etag"], "\"v1\"");
        assert_eq!(filtered["location"], "/next");
        for dropped in ["set-cookie", "authorization", "x-custom"] {
            assert!(
                !filtered.contains_key(dropped),
                "{dropped} must not cross in a reply"
            );
        }
    }

    /// Q4: credential-carrying and proxy-claiming inner headers are stripped before
    /// forwarding; an ordinary header is not.
    #[test]
    fn http_header_forwarding_strips_credential_and_proxy_headers() {
        for stripped in [
            "authorization",
            "cookie",
            "host",
            "content-length",
            "cf-access-jwt-assertion",
            "x-forwarded-user",
            "x-forwarded-for",
        ] {
            assert!(!http_header_forwarded(stripped), "{stripped} is stripped");
        }
        assert!(http_header_forwarded("accept"));
        assert!(http_header_forwarded("content-type"));
    }

    /// Q6: an over-cap body is cut until the serialized reply fits the cap, with the
    /// status and headers kept and `truncated` set.
    #[test]
    fn entry_reply_body_truncates_to_the_serialized_cap() {
        let raw = vec![b'x'; MAX_ENTRY_HTTP_REPLY_BYTES];
        let body = entry_reply_body(200, serde_json::Map::new(), raw, false);
        assert_eq!(body["schema"], "entry.reply.v1");
        assert_eq!(body["status"], 200);
        assert_eq!(body["truncated"], true);
        let serialized = serde_json::to_vec(&body).expect("serializes");
        assert!(
            serialized.len() <= MAX_ENTRY_HTTP_REPLY_BYTES,
            "the reply fits the cap: {}",
            serialized.len()
        );
    }

    /// Q3: each http dispatch - answered or refused at the entry layer - writes exactly
    /// one `entry_route` audit row, joined by the request id, naming the entry device,
    /// carrying the verified principal as actor and the router status or refusal code.
    #[tokio::test]
    async fn http_dispatch_writes_one_entry_route_row_per_call() {
        let (console, _dir) = console();
        let app = console.app();
        let handler = handler(console.router(), Arc::clone(&app), true);
        let assertion = minted_assertion(&handler).await;
        let principal =
            verify_assertion(&app, &assertion, NOW).expect("the minted assertion verifies");
        let answered = handler(
            caller_id(),
            EntryCall::new(
                ENTRY_OP_HTTP_REQUEST,
                http_call(
                    &assertion,
                    "GET",
                    "fleet.list",
                    "/fleet",
                    None,
                    "cccccccccccccccccccccccccccccccc",
                ),
            ),
        )
        .await;
        assert!(answered.ok, "the answered call: {answered:?}");
        let refused = handler(
            caller_id(),
            EntryCall::new(
                ENTRY_OP_HTTP_REQUEST,
                http_call(
                    &assertion,
                    "GET",
                    "fleet.list",
                    "/tokens",
                    None,
                    "dddddddddddddddddddddddddddddddd",
                ),
            ),
        )
        .await;
        assert_eq!(refused, EntryReply::refused("route_mismatch"));
        // A body `validate` refuses before the arm runs is a refusal too: one row,
        // the closed code, and no actor - nothing was verified.
        let malformed = handler(
            caller_id(),
            EntryCall::new(
                ENTRY_OP_HTTP_REQUEST,
                http_call(
                    &assertion,
                    "GET",
                    "",
                    "/fleet",
                    None,
                    "ffffffffffffffffffffffffffffffff",
                ),
            ),
        )
        .await;
        assert_eq!(malformed, EntryReply::refused("malformed"));

        let rows = app.audit.newest_blocking(100);
        let entry_rows: Vec<&Value> = rows
            .iter()
            .filter(|row| row["kind"] == "entry_route")
            .collect();
        assert_eq!(
            entry_rows.len(),
            3,
            "one row per dispatch, refusals included: {entry_rows:?}"
        );
        let answered_row = entry_rows
            .iter()
            .find(|row| row["trace"] == "cccccccccccccccccccccccccccccccc")
            .expect("the answered call's row");
        assert_eq!(answered_row["device_id"], "cd".repeat(32));
        assert_eq!(answered_row["status"], 200);
        assert_eq!(answered_row["actor"], principal.principal.as_hex());
        let refused_row = entry_rows
            .iter()
            .find(|row| row["trace"] == "dddddddddddddddddddddddddddddddd")
            .expect("the refused call's row");
        assert_eq!(refused_row["detail"], "route_mismatch");
        assert_eq!(refused_row["actor"], principal.principal.as_hex());
        let malformed_row = entry_rows
            .iter()
            .find(|row| row["trace"] == "ffffffffffffffffffffffffffffffff")
            .expect("the malformed call's row");
        assert_eq!(malformed_row["detail"], "malformed");
        assert!(
            malformed_row
                .get("actor")
                .is_none_or(|actor| actor.is_null()),
            "nothing verified, so no actor: {malformed_row:?}"
        );
    }

    /// Q5: under the verified assertion a POST dispatches with no session cookie and no
    /// CSRF token - the entry identity branch is the credential. (The rename names a
    /// device the fresh console does not hold; the handler's own status is the answer's
    /// business, the entry layer's is only that it answered at all.)
    #[tokio::test]
    async fn an_http_post_dispatches_under_the_assertion_without_a_session() {
        let (console, _dir) = console();
        let handler = handler(console.router(), console.app(), true);
        let assertion = minted_assertion(&handler).await;
        let device = "ef".repeat(32);
        let payload = base64_encode(b"{\"name\":\"renamed\"}");
        let reply = handler(
            caller_id(),
            EntryCall::new(
                ENTRY_OP_HTTP_REQUEST,
                http_call(
                    &assertion,
                    "POST",
                    "fleet.rename",
                    &format!("/fleet/{device}/name"),
                    Some(&payload),
                    "eeeeeeeeeeeeeeeeeeeeeeeeeeeeeeee",
                ),
            ),
        )
        .await;
        assert!(reply.ok, "the entry layer answered: {reply:?}");
        assert_eq!(reply.body["schema"], "entry.reply.v1");
        // Reached the handler authenticated, not bounced as anonymous (401) or as a
        // session POST missing its CSRF token (403): the verified assertion is the
        // credential on the entry branch.
        let status = reply.body["status"].as_u64().expect("a router status");
        assert!(
            status != 401 && status != 403,
            "the POST ran under the assertion, not refused: {reply:?}"
        );
    }

    /// I-2: a forwarded `accept-encoding` must not let the shared router's
    /// CompressionLayer encode the inner body. The reply's closed header
    /// allowlist carries no `content-encoding`, so coding bytes would reach
    /// the entry device (and through it the browser) wearing identity's
    /// clothes. The strip is the minimal surface: `accept-encoding` alone is
    /// dropped; an ordinary header still forwards.
    #[tokio::test]
    async fn an_http_entry_reply_over_the_compression_floor_stays_identity_without_a_coding_header()
    {
        let (console, _dir) = console();
        let handler = handler(console.router(), console.app(), true);
        let assertion = minted_assertion(&handler).await;
        let mut body = http_call(
            &assertion,
            "GET",
            "tools.list",
            "/tools",
            None,
            "abababababababababababababababab",
        );
        body["headers"]["accept-encoding"] = json!("gzip");
        let reply = handler(
            caller_id(),
            EntryCall::new(summrise_protocol::ENTRY_OP_HTTP_REQUEST, body),
        )
        .await;
        assert!(reply.ok, "the entry layer answered: {reply:?}");
        assert_eq!(reply.body["status"], 200, "{reply:?}");
        assert!(
            reply.body["headers"].get("content-encoding").is_none(),
            "an identity body carries no coding header: {:?}",
            reply.body["headers"]
        );
        let encoded = reply.body["body_b64"]
            .as_str()
            .expect("the reply carries a body");
        let decoded =
            crate::captures::decode_base64(encoded).expect("the reply body is padded base64");
        assert!(
            decoded.len() > 256,
            "the catalogue clears the compression floor: {} bytes",
            decoded.len()
        );
        let value: Value = serde_json::from_slice(&decoded).expect(
            "the reply body is the plain JSON its headers describe, not unnamed coding bytes",
        );
        assert!(
            value.as_array().is_some_and(|tools| !tools.is_empty()),
            "the tools catalogue answers as a non-empty array: {value}"
        );
        // The mechanism, pinned: the coding offer is the one header stripped
        // here; an ordinary header still forwards.
        assert!(
            !http_header_forwarded("accept-encoding"),
            "the entry layer must not forward the browser's offered codings"
        );
        assert!(
            http_header_forwarded("accept"),
            "only the coding offer is stripped, ordinary headers still forward"
        );
    }
}
