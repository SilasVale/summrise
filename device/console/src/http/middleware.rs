//! The console's request layers and fallback: the ops capability gate, the no-store header and
//! the not-found answer.
//!
//! Split from `http.rs` as one contiguous section. The router in `http.rs` still owns the layer
//! and fallback registration; this module owns the middleware bodies. Its reach into the parent is
//! the shared seams every operator route uses: `AppState`, `ApiError`, the ops viewer and the
//! audit/denial vocabulary.

use super::*;

/// The capability layer over the ops namespace only.
///
/// A legacy path returns through `next` before a header is read or an audit line is written, so
/// `/events` and every other existing route keep their bytes. An ops path gets a [`ops::Viewer`]
/// inserted into its extensions; an unauthorized one gets a JSON refusal, recorded in the audit
/// when it proved a credential and in the denial log when it did not. The heartbeat's caller is a
/// host push rather than a page, but it authenticates with the same verified principal: the Bearer
/// is checked against the console's identity, never accepted on presence alone.
pub(super) async fn ops_capability_gate(
    State(app): State<AppState>,
    request: axum::extract::Request,
    next: axum::middleware::Next,
) -> Response {
    if !ops::is_ops_path(request.uri().path()) {
        return next.run(request).await;
    }
    let (mut parts, body) = request.into_parts();
    let path = parts.uri.path().to_owned();
    // The peer address is what makes a proxy's claim believable; a request cannot carry it in a
    // header.
    let peer = parts
        .extensions
        .get::<ConnectInfo<SocketAddr>>()
        .map(|ConnectInfo(address)| address.ip());
    let has_bearer = parts
        .headers
        .get(header::AUTHORIZATION)
        .and_then(|value| value.to_str().ok())
        .is_some_and(|value| value.starts_with("Bearer ") && value.len() > 7);
    // One authentication read serves both the 401 below and the viewer: the capability set is
    // derived from this principal, never from a header it sent.
    let operator = app.operator_from(&parts.headers, peer, None);
    // The audit's actor is the authenticated principal alone, in the bounded `Operator::label`
    // vocabulary (`session` / `access:<email>` / `proxy:<login>`). It is computed here, from the
    // verified identity, so no request header or body can choose it.
    let actor = ops::Actor(operator.as_ref().map(Operator::label));
    // Migration only: the configured trusted proxy is the one peer allowed to assert the legacy
    // ops headers (it is expected to strip the client's copies). Without the flag they are inert.
    let trusted_headers = app
        .trusted_proxy
        .is_some_and(|trusted| peer == Some(trusted));
    let now_ms = (app.now)();
    // A host push authenticates with the same principal as every other ops route. Its viewer is
    // derived from that verified identity, never from the Bearer's mere presence or a viewer
    // header, and the heartbeat grant is the door's scope rather than a claim the client made.
    let viewer = if path == "/ops/heartbeat" {
        let Some(operator) = &operator else {
            // An unauthenticated caller must never rotate the operator's audit away: these
            // refusals live in the rate-limited denial log, not in `audit.jsonl`.
            let (error, detail) = if has_bearer {
                (
                    ApiError::unauthorized().with_invalid_bearer(),
                    "invalid heartbeat bearer",
                )
            } else {
                (
                    ApiError::unauthorized().challenging(),
                    "missing heartbeat bearer",
                )
            };
            return app
                .refuse_attributed(&parts.headers, "/ops/heartbeat", peer, None, error, detail)
                .await
                .into_response();
        };
        ops::Viewer {
            id: operator.label(),
            grants: vec![ops::Viewer::HEARTBEAT.to_owned()],
        }
    } else if trusted_headers {
        ops::Viewer::from_headers(&parts.headers)
    } else if let Some(operator) = &operator {
        ops::Viewer::from_principal(operator, &app.ops_policy)
    } else {
        ops::Viewer::default()
    };
    // Auth precedes the flag: an anonymous caller never learns whether ops is enabled, and a
    // client-supplied capability header is never a credential. Health is a diagnostic shape.
    if path != "/ops/health" && path != "/ops/heartbeat" && operator.is_none() {
        // An unauthenticated caller must never be able to rotate the operator's audit history:
        // the refusal goes to the rate-limited, capped denial log, never to `audit.jsonl`
        // (F-D; `audit.rs` and `denials.rs` state the same boundary).
        // The matched route, not `path`: that string is the caller's and unbounded.
        let route = parts
            .extensions
            .get::<MatchedPath>()
            .map(|matched| matched.as_str().to_owned());
        app.refuse_attributed(
            &parts.headers,
            route.as_deref().unwrap_or("unknown"),
            peer,
            None,
            ApiError::unauthorized(),
            "unauthorized",
        )
        .await;
        return (
            StatusCode::UNAUTHORIZED,
            Json(json!({ "error": "unauthorized" })),
        )
            .into_response();
    }
    // Every subscribe/resume/refusal is an audit line (backend §5). No body, id or secret is written.
    let audit_line = |status: u16, detail: Option<&'static str>| crate::audit::Entry {
        ts_ms: now_ms,
        kind: if status < 400 {
            "ops_view"
        } else {
            "ops_denied"
        },
        device_id: None,
        status,
        detail,
        tool: None,
        txn: None,
        token_id: None,
        caller: Some(crate::audit::Caller::Client),
        machine_seq: None,
        trace: None,
        actor: actor.as_deref(),
    };
    match ops::capability::authorize(&viewer, &path, app.ops.mode, has_bearer) {
        Ok(()) => {
            // `/ops/health` is the one route an anonymous caller can reach: a diagnostic shape
            // with no principal to attribute an action to. It writes no audit line, so
            // unauthenticated traffic can never rotate the operator's audit history (F-D); an
            // authenticated view is audited, and a refusal is audited only when it proved a
            // credential (the anonymous refusal went to the denial log above).
            if operator.is_some() {
                let _ = app
                    .audit
                    .append(&audit_line(200, Some("ops_view_granted")))
                    .await;
            }
            parts.extensions.insert(viewer);
            parts.extensions.insert(actor.clone());
            next.run(axum::extract::Request::from_parts(parts, body))
                .await
        }
        Err(refusal) => {
            let status = refusal.status().as_u16();
            let _ = app
                .audit
                .append(&audit_line(status, Some(refusal.code())))
                .await;
            refusal.into_response()
        }
    }
}

/// Every answer this console gives is for one request, and a cache that disagrees is how a browser
/// keeps running yesterday's page — or yesterday's `{"authenticated":false}` — after a deploy or a
/// login. One layer says so instead of a list of routes that has to stay complete as routes are added.
///
/// The one exception is a screen capture: it answers its own `private, max-age=60`, because the image
/// is the operator's own and a minute of browser cache saves the second fetch that opening the same
/// row again would cost.
pub(super) async fn no_store(
    request: axum::extract::Request,
    next: axum::middleware::Next,
) -> Response {
    let is_shot = request.uri().path().starts_with("/activity/shot/");
    let mut response = next.run(request).await;
    // Only a served image keeps its own header. A 401 or a 404 on the same path is no-store like
    // everything else, so a refusal is never what a browser shows after the operator signs in.
    if !(is_shot && response.status() == StatusCode::OK) {
        response.headers_mut().insert(
            header::CACHE_CONTROL,
            axum::http::HeaderValue::from_static("no-store"),
        );
    }
    // The credential-entry surface must not be frameable: a clickjacked token box is the one way a
    // page this small can leak the operator secret.
    response.headers_mut().insert(
        header::X_FRAME_OPTIONS,
        axum::http::HeaderValue::from_static("DENY"),
    );
    // **THE BROWSER MITIGATES NOTHING IT WAS NOT TOLD.** `X-Frame-Options` was the only one of these
    // the console sent (measured 2026-10-29: `x-frame-options`, `cache-control`, `content-type`).
    // A browser that sniffs is a browser that can run what the console meant as a download; a
    // console page can carry a device id in its path, and a referrer leaks it to whatever the page
    // links to. The CSP line constrains nothing the console does — no frames, no plugins, no base
    // rewrite — so the inline terminal bootstrap keeps working.
    response.headers_mut().insert(
        header::X_CONTENT_TYPE_OPTIONS,
        axum::http::HeaderValue::from_static("nosniff"),
    );
    response.headers_mut().insert(
        header::REFERRER_POLICY,
        axum::http::HeaderValue::from_static("no-referrer"),
    );
    response.headers_mut().insert(
        header::CONTENT_SECURITY_POLICY,
        axum::http::HeaderValue::from_static(
            "frame-ancestors 'none'; object-src 'none'; base-uri 'self'",
        ),
    );
    response
}

/// Any path the router does not own. **A TYPED OR SHARED PATH IS A PERSON, NOT A BOT** (the hundred-and-forty-fourth list).
///
/// Measured 2026-11-12 against the live console: `GET /activity` answered **404 with an empty body** — a blank page. The page
/// routes in the URL's HASH (`/#/activity`), which is a fine decision for links this page makes and a trap for every link a
/// person types, pastes or shares: the URL names a destination and the console answers nothing at all. A path that LOOKS like a
/// destination now answers a redirect to `/#<path>`, so the page a person asked for is the page they get.
///
/// **AND EVERYTHING ELSE IS STILL A PLAIN 404.** A client probing an API must not be handed the page: `/api/…`, `/mcp`, the
/// device and audit namespaces and any path whose last segment carries a dot (a file) keep the old answer, which is the
/// honest one.
pub(super) async fn not_found(uri: axum::http::Uri) -> Response {
    let path = uri.path();
    const NOT_A_PAGE: &[&str] = &[
        "/api",
        "/mcp",
        "/devices",
        "/fleet",
        "/audit",
        "/tokens",
        "/grants",
        "/events",
        "/installer",
        "/mesh",
        "/terminal",
        "/denials",
        "/health",
        "/app",
        "/next",
        "/session",
        "/logout",
        "/enroll",
        // **THE ENTRY DOOR'S NAMESPACE IS NOT A PAGE** (2.0.50). The device serves `/entry/identity`
        // and the rest of `/entry/*`; the console serves none of it. Without this row the page
        // fallback answered `GET /entry/identity?nonce=…` with a 303 to `/#entry/identity`; the
        // page's boot read followed it to the HTML page, read a 200 document as
        // `entry_identity_invalid`, and replaced the whole `<App/>` — sign-in form included — with
        // the identity warning. A 404 is the page's `not-entry-origin` answer, and it is the only
        // answer that leaves the app mounted.
        "/entry",
        "/activity/shot",
        "/favicon",
    ];
    let looks_like_a_page = !NOT_A_PAGE.iter().any(|prefix| path.starts_with(prefix))
        && !path.rsplit('/').next().unwrap_or("").contains('.');
    if !looks_like_a_page {
        return StatusCode::NOT_FOUND.into_response();
    }
    let mut response = Response::new(axum::body::Body::empty());
    *response.status_mut() = StatusCode::SEE_OTHER;
    // **THE PAGE'S OWN FRAGMENT SPELLING** (`surface-link.ts`: `#activity`, `#device/<tab>`), not a path with a slash: the
    // first version of this redirect emitted `/#/activity`, the page did not recognise it and silently fell back to `#home`
    // — measured 2026-11-12 in a browser, one round after the redirect landed.
    let fragment = path.trim_start_matches('/');
    match format!("/#{fragment}").parse() {
        Ok(location) => {
            response
                .headers_mut()
                .insert(axum::http::header::LOCATION, location);
            response
        }
        // A path that cannot be a header is not a page this console can name; the plain answer is the safe one.
        Err(_) => StatusCode::NOT_FOUND.into_response(),
    }
}

#[cfg(test)]
mod tests {
    use axum::http::{StatusCode, Uri};

    use super::not_found;

    /// **A TYPED PATH LANDS ON THE PAGE IT NAMES; AN API PATH STAYS A 404** (the hundred-and-forty-fourth list). Measured
    /// live 2026-11-12: `GET /activity` answered 404 with an empty body, because this console routes in the hash.
    #[tokio::test]
    async fn a_typed_path_lands_on_its_page_and_an_api_path_stays_a_404() {
        let typed = not_found(Uri::from_static("/activity")).await;
        assert_eq!(typed.status(), StatusCode::SEE_OTHER);
        assert_eq!(typed.headers().get("location").unwrap(), "/#activity");

        // A nested destination keeps its whole path; nothing is guessed away.
        let nested = not_found(Uri::from_static("/device/abc")).await;
        assert_eq!(nested.headers().get("location").unwrap(), "/#device/abc");

        // The API, the transport and files keep the honest answer.
        for path in [
            "/api/nope",
            "/mcp",
            "/fleet/x/y",
            "/files/a.png",
            "/activity/shot/d/1",
        ] {
            let answer = not_found(Uri::from_static(path)).await;
            assert_eq!(answer.status(), StatusCode::NOT_FOUND, "{path}");
        }
    }
}
