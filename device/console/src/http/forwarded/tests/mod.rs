//! The forwarded module's tests, one file per cluster.

use super::*;
use axum::body::Body;
use axum::http::{header, HeaderMap, HeaderValue, Request, StatusCode};
use axum::response::Response;
use serde_json::{json, Value};
use std::sync::Arc;
use tower::ServiceExt;

use crate::assertion;
use crate::config::StartupError;
use crate::hex;
use crate::workspace::{PrincipalId, Role};

use super::super::{lock, session::new_session, Console};
mod cookie;
mod csrf;
mod origin;

async fn body_json(response: Response) -> Value {
    let bytes = axum::body::to_bytes(response.into_body(), 1 << 20)
        .await
        .expect("a body");
    serde_json::from_slice(&bytes).unwrap_or(Value::Null)
}

// ---- CSRF-1 (L34 pack): origin gate, Secure cookie mode, sign-in origin check ----
//
// RED-first per the task pack: these tests name the production functions
// (`csrf_origin_ok`, `parse_allowed_origins`, `parse_secure_cookie`,
// `secure_cookie`) that the fix must provide. Env parsing is tested only
// through the pure parsers; integration fixtures inject `allowed_origins`
// / `secure_cookie` into `Inner` instead of mutating process env.

fn csrf_verb(verb: &str) -> axum::http::Method {
    verb.parse().expect("a method")
}

fn csrf_map(entries: &[(&'static str, &str)]) -> HeaderMap {
    let mut headers = HeaderMap::new();
    for (name, value) in entries {
        headers.insert(
            name.parse::<axum::http::HeaderName>()
                .expect("a header name"),
            value.parse().expect("a header value"),
        );
    }
    headers
}

const CSRF_COOKIE: &str = "summrise_session=00";

const CSRF_GOOD_ORIGIN: &str = "https://console.test";

/// A console for the gate matrix: env-equivalent fields injected into
/// `Inner` (never process env), both feature flags on, one live session.
async fn csrf_console(allowed: Option<Vec<String>>, secure: SecureCookieMode) -> (Console, String) {
    let mut console = super::super::ops_http_tests::real_console();
    {
        let inner = Arc::get_mut(&mut console.inner).expect("the test owns the console");
        inner.allowed_origins = allowed;
        inner.secure_cookie = secure;
        inner.c1_assertions = true;
        inner.p3_principals = true;
    }
    let (_session, token) = new_session(
        &console.inner,
        "token",
        &console.inner.workspace_id(),
        Role::Admin,
        PrincipalId::OWNER,
    )
    .await;
    (console, format!("summrise_session={}", hex::encode(&token)))
}
