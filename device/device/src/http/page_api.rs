//! The page API request binding and its one-pass authorization.
//!
//! [`page_api_binding`] and [`page_api_binding_body`] name the exact call a proof signs, and
//! [`authorize_page_api`] verifies the principal against that binding. Every page door builds
//! its binding here; the routes stay in [`crate::http`].

use super::*;

/// Authorize one page API call: the principal is verified against exactly this request in the
/// door's one pass, then the legacy panel token / grant fallback runs as before.
///
/// The door is the caller's so a test can inject a pinned one; the route builds it from this
/// boot's console facts. `request` is the call being served, never a hash the caller computed.
pub(super) fn authorize_page_api(
    door: Option<&crate::remote::PrincipalDoor<'_>>,
    auth: &crate::ops_console::ConsoleAuth,
    headers: &HeaderMap,
    request: &crate::principal::RequestBinding<'_>,
    now_ms: u64,
) -> Result<crate::ops_console::Admission, crate::ops_console::Refusal> {
    crate::ops_console::authorize_with_principal(headers, auth, now_ms, door, request)
}

/// The page API request binding for one HTTP call: the method, the request path exactly as the
/// sender wrote it (query included, since that is what it hashed), and the parsed body - which a
/// GET has none of. Nothing else identifies the call.
pub(super) fn page_api_binding<'a>(
    method: &'a Method,
    uri: &'a Uri,
) -> crate::principal::RequestBinding<'a> {
    page_api_binding_body(method, uri, None)
}

/// The same binding for a call that carries a parsed JSON (or form-fields) body: the holder
/// signs the canonical form of exactly this value, so a proof captured from one call cannot
/// authorize another body at the same path.
pub(super) fn page_api_binding_body<'a>(
    method: &'a Method,
    uri: &'a Uri,
    body: Option<&'a serde_json::Value>,
) -> crate::principal::RequestBinding<'a> {
    crate::principal::RequestBinding::PageApi {
        method: method.as_str(),
        path: uri
            .path_and_query()
            .map_or_else(|| uri.path(), |path| path.as_str()),
        body,
    }
}
